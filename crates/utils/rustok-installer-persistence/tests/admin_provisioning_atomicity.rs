use rustok_core::{ModuleRegistry, UserRole};
use rustok_installer::{
    AdminBootstrap, DatabaseConfig, DatabaseEngine, InstallEnvironment, InstallPlan,
    InstallProfile, InstallTopology, InstallTopologyMode, ModuleSelection, SecretMode, SecretValue,
    SeedModulePort, SeedPrincipalPort, SeedProfile, SeedUserRequest, TenantBootstrap,
};
use rustok_installer_persistence::{InstallerStaticModuleSettings, SeaOrmInstallerBootstrapPorts};
use rustok_migrations::SqliteTestMigrator as Migrator;
use rustok_test_utils::db::setup_test_db_with_migrations;
use sea_orm::{ConnectionTrait, DbBackend, Statement};
use uuid::Uuid;

struct SeedTestModule;

impl rustok_core::MigrationSource for SeedTestModule {
    fn migrations(&self) -> Vec<Box<dyn sea_orm_migration::MigrationTrait>> {
        Vec::new()
    }
}

#[async_trait::async_trait]
impl rustok_core::RusToKModule for SeedTestModule {
    fn slug(&self) -> &'static str {
        "seed_test"
    }
    fn name(&self) -> &'static str {
        "Seed test"
    }
    fn description(&self) -> &'static str {
        "Installer lifecycle test"
    }
    fn version(&self) -> &'static str {
        "0.1.0"
    }
}

fn test_plan(email: &str) -> InstallPlan {
    InstallPlan {
        placement: rustok_installer::InstancePlacement::new("."),
        environment: InstallEnvironment::Test,
        profile: InstallProfile::Monolith,
        database: DatabaseConfig {
            engine: DatabaseEngine::Sqlite,
            url: SecretValue::Plaintext {
                value: "sqlite::memory:".to_string(),
            },
            create_if_missing: false,
        },
        tenant: TenantBootstrap {
            slug: "installer-atomicity".to_string(),
            name: "Installer Atomicity".to_string(),
        },
        admin: AdminBootstrap {
            email: email.to_string(),
            password: SecretValue::Plaintext {
                value: "unused-plan-password".to_string(),
            },
        },
        modules: ModuleSelection::default(),
        topology: InstallTopology::for_mode(InstallTopologyMode::Monolith)
            .bind_composition("test-distribution@1".to_string(), "a".repeat(64)),
        seed_profile: SeedProfile::Minimal,
        import_demo_data: false,
        secrets_mode: SecretMode::Env,
    }
}

async fn insert_tenant(db: &sea_orm::DatabaseConnection, tenant_id: Uuid) {
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO tenants (id, name, slug, domain, settings, default_locale, is_active) VALUES (?1, ?2, ?3, NULL, ?4, ?5, TRUE)",
        vec![
            tenant_id.into(),
            "Installer Atomicity".into(),
            "installer-atomicity".into(),
            serde_json::json!({}).into(),
            "en".into(),
        ],
    ))
    .await
    .expect("insert tenant");
}

async fn insert_reserved_slug_collision(
    db: &sea_orm::DatabaseConnection,
    tenant_id: Uuid,
    slug: &str,
) {
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO roles (id, tenant_id, name, slug, description, is_system) VALUES (?1, ?2, ?3, ?4, NULL, FALSE)",
        vec![
            Uuid::new_v4().into(),
            tenant_id.into(),
            "User-defined collision".into(),
            slug.into(),
        ],
    ))
    .await
    .expect("insert reserved role slug collision");
}

async fn bootstrap_user_count(
    db: &sea_orm::DatabaseConnection,
    tenant_id: Uuid,
    email: &str,
) -> i64 {
    db.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "SELECT COUNT(*) AS total FROM users WHERE tenant_id = ?1 AND email = ?2",
        vec![tenant_id.into(), email.into()],
    ))
    .await
    .expect("query bootstrap users")
    .expect("count row")
    .try_get("", "total")
    .expect("read user count")
}

#[tokio::test]
async fn role_failure_rolls_back_new_admin_identity() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant_id = Uuid::new_v4();
    let admin_email = "atomic-admin@example.com";
    insert_tenant(&db, tenant_id).await;
    insert_reserved_slug_collision(&db, tenant_id, "super_admin").await;

    let registry = ModuleRegistry::new();
    let ports = SeaOrmInstallerBootstrapPorts::new(db.clone(), &registry, Vec::new());
    let error = ports
        .provision_admin(
            &test_plan(admin_email),
            tenant_id,
            "strong-test-password-12345",
        )
        .await
        .expect_err("reserved slug collision must reject admin provisioning");

    assert!(error.to_string().contains("super_admin"));
    assert_eq!(bootstrap_user_count(&db, tenant_id, admin_email).await, 0);
}

#[tokio::test]
async fn seed_role_failure_rolls_back_new_customer_identity() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant_id = Uuid::new_v4();
    let customer_email = "atomic-customer@example.com";
    insert_tenant(&db, tenant_id).await;
    insert_reserved_slug_collision(&db, tenant_id, "customer").await;

    let registry = ModuleRegistry::new();
    let ports = SeaOrmInstallerBootstrapPorts::new(db.clone(), &registry, Vec::new());
    let error = ports
        .ensure_seed_principal(
            SeedUserRequest {
                tenant_id,
                email: customer_email.to_string(),
                name: "Atomic Customer".to_string(),
                password: "strong-test-password-12345".to_string(),
            },
            UserRole::Customer,
        )
        .await
        .expect_err("reserved customer slug collision must reject seed principal provisioning");

    assert!(error.to_string().contains("customer"));
    assert_eq!(
        bootstrap_user_count(&db, tenant_id, customer_email).await,
        0
    );
}

#[tokio::test]
async fn successful_provisioning_commits_identity_and_role_together() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant_id = Uuid::new_v4();
    let admin_email = "committed-admin@example.com";
    insert_tenant(&db, tenant_id).await;

    let registry = ModuleRegistry::new();
    let ports = SeaOrmInstallerBootstrapPorts::new(db.clone(), &registry, Vec::new());
    let outcome = ports
        .provision_admin(
            &test_plan(admin_email),
            tenant_id,
            "strong-test-password-12345",
        )
        .await
        .expect("admin provisioning should commit");

    assert!(outcome.created);
    assert_eq!(outcome.email, admin_email);
    assert_eq!(bootstrap_user_count(&db, tenant_id, admin_email).await, 1);

    let role_links: i64 = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS total FROM user_roles ur JOIN roles r ON r.id = ur.role_id WHERE ur.user_id = ?1 AND r.tenant_id = ?2 AND r.slug = ?3 AND r.is_system = TRUE",
            vec![outcome.user_id.into(), tenant_id.into(), "super_admin".into()],
        ))
        .await
        .expect("query superadmin assignment")
        .expect("role count row")
        .try_get("", "total")
        .expect("read role count");
    assert_eq!(role_links, 1);
}

#[tokio::test]
async fn installation_verifies_the_persisted_admin_role_not_just_the_email() {
    use rustok_installer_persistence::verify_installer_identity;

    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant_id = Uuid::new_v4();
    insert_tenant(&db, tenant_id).await;
    let registry = ModuleRegistry::new();
    let ports = SeaOrmInstallerBootstrapPorts::new(db.clone(), &registry, Vec::new());
    let email = "installer-admin@example.test";
    let existing = ports
        .ensure_seed_principal(
            SeedUserRequest {
                tenant_id,
                email: email.into(),
                name: "Customer".into(),
                password: "strong-test-password-12345".into(),
            },
            UserRole::Customer,
        )
        .await
        .unwrap();

    let error = verify_installer_identity(&db, &test_plan(email), tenant_id)
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("expected system SuperAdmin role")
    );

    for status in ["inactive", "active"] {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE users SET status = ?1 WHERE tenant_id = ?2 AND id = ?3",
            [status.into(), tenant_id.into(), existing.id.into()],
        ))
        .await
        .unwrap();
        if status == "inactive" {
            let error = verify_installer_identity(&db, &test_plan(email), tenant_id)
                .await
                .unwrap_err();
            assert!(error.to_string().contains("missing or inactive"));
        }
    }

    let error = ports
        .provision_admin(&test_plan(email), tenant_id, "strong-test-password-12345")
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("cannot grant SuperAdmin to an existing account")
    );

    let seed_error = ports
        .ensure_seed_principal(
            SeedUserRequest {
                tenant_id,
                email: email.into(),
                name: "Existing user".into(),
                password: "strong-test-password-12345".into(),
            },
            UserRole::SuperAdmin,
        )
        .await
        .unwrap_err();
    assert!(
        seed_error
            .to_string()
            .contains("cannot grant SuperAdmin to an existing account")
    );
    assert!(
        rustok_rbac::has_system_role_membership_on(
            &db,
            tenant_id,
            existing.id,
            &UserRole::Customer,
        )
        .await
        .unwrap()
    );
    assert!(
        !rustok_rbac::has_system_role_membership_on(
            &db,
            tenant_id,
            existing.id,
            &UserRole::SuperAdmin,
        )
        .await
        .unwrap()
    );

    let fresh_email = "fresh-installer-admin@example.test";
    let plan = test_plan(fresh_email);
    let admin = ports
        .provision_admin(&plan, tenant_id, "strong-test-password-12345")
        .await
        .unwrap();
    assert!(admin.created);
    let error = verify_installer_identity(&db, &plan, Uuid::new_v4())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("resolved to unexpected tenant"));
    let retry = ports
        .provision_admin(&plan, tenant_id, "unused replacement password")
        .await
        .unwrap();
    assert!(!retry.created);
    assert_eq!(retry.user_id, admin.user_id);
    assert_eq!(
        verify_installer_identity(&db, &plan, tenant_id)
            .await
            .unwrap()
            .1,
        admin.user_id
    );
}

#[tokio::test]
async fn installation_refuses_to_seed_or_verify_an_inactive_tenant() {
    use rustok_installer::InstallVerificationPort;
    use rustok_installer_persistence::SeaOrmInstallerApplyPorts;

    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant_id = Uuid::new_v4();
    insert_tenant(&db, tenant_id).await;
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "UPDATE tenants SET is_active = FALSE WHERE id = ?1",
        [tenant_id.into()],
    ))
    .await
    .unwrap();

    let registry = ModuleRegistry::new().register(rustok_channel::ChannelModule);
    let seed = SeaOrmInstallerBootstrapPorts::new(db.clone(), &registry, Vec::new());
    let plan = test_plan("admin@example.test");
    let error = seed
        .apply_seed_profile(&plan, "installer")
        .await
        .unwrap_err();
    assert!(error.to_string().contains("is inactive"));
    let channels = rustok_channel::ChannelService::new(db.clone());
    assert!(
        channels
            .get_default_channel(tenant_id)
            .await
            .unwrap()
            .is_none()
    );

    let verifier = SeaOrmInstallerApplyPorts::new(&registry);
    let error = verifier
        .verify_installation(&db, &plan, tenant_id)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("is inactive"));
}

#[tokio::test]
async fn installation_without_demo_provisions_one_initial_channel_and_preserves_existing_choices() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let registry = ModuleRegistry::new().register(rustok_channel::ChannelModule);
    let ports = SeaOrmInstallerBootstrapPorts::new(db.clone(), &registry, Vec::new());
    let mut plan = test_plan("admin@example.test");
    plan.seed_profile = SeedProfile::None;
    let first = ports.apply_seed_profile(&plan, "installer").await.unwrap();
    assert!(first.tenant_created);
    assert!(!first.demo_customer_created);

    let service = rustok_channel::ChannelService::new(db);
    let default = service
        .get_default_channel(first.tenant_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(default.channel.slug, "default");
    assert_eq!(default.channel.name, "Default Channel");
    assert!(default.channel.is_active);
    assert!(default.channel.is_default);
    assert_eq!(default.channel.settings, serde_json::json!({}));

    let retry = ports
        .apply_seed_profile(&plan, "rustok-cli install apply")
        .await
        .unwrap();
    assert!(!retry.tenant_created);
    assert_eq!(retry.tenant_id, first.tenant_id);
    let (channels, count) = service.list_channels(first.tenant_id, 1, 10).await.unwrap();
    assert_eq!(count, 1);
    assert_eq!(channels[0].id, default.channel.id);

    let custom = service
        .create_channel(rustok_channel::CreateChannelInput {
            tenant_id: first.tenant_id,
            slug: "storefront".into(),
            name: "Storefront".into(),
            settings: None,
        })
        .await
        .unwrap();
    service
        .set_default_channel_for_tenant(first.tenant_id, custom.id)
        .await
        .unwrap();
    ports.apply_seed_profile(&plan, "installer").await.unwrap();
    let current = service
        .get_default_channel(first.tenant_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.channel.id, custom.id);
}

#[tokio::test]
async fn seed_module_retry_reuses_original_revision_and_detects_later_change() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant_id = Uuid::parse_str("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa").unwrap();
    insert_tenant(&db, tenant_id).await;
    let registry = ModuleRegistry::new().register(SeedTestModule);
    let ports = SeaOrmInstallerBootstrapPorts::new(db.clone(), &registry, Vec::new());
    let error = ports
        .set_seed_module_enabled(tenant_id, "seed_test", true, "installer")
        .await
        .expect_err("a fresh enable must reject missing release schema evidence");
    assert!(error.to_string().contains("settings schema"));
    assert_eq!(
        rustok_modules::StaticTenantLifecycleStore::snapshot(&db, tenant_id, "seed_test")
            .await
            .unwrap()
            .revision,
        0
    );
    let operation_count: i64 = db
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS total FROM module_operations".to_string(),
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "total")
        .unwrap();
    assert_eq!(
        operation_count, 0,
        "missing schema must not admit an operation"
    );

    // A command admitted before the schema evidence became unavailable keeps
    // its immutable identity and can still replay. The UUIDs are fixed seed
    // command identities for this tenant, slug, direction, and actor.
    let actor_id = Uuid::parse_str("ac7dbb8d-28bc-8a4f-89cc-af369815a14e").unwrap();
    let key = Uuid::parse_str("6d81df5b-de9b-8a44-b5b6-41ad181cc166").unwrap();
    rustok_modules::ModuleControlPlane::new(db.clone())
        .lifecycle(&registry, Vec::new())
        .with_static_settings_schema("seed_test".to_string(), Default::default())
        .toggle(rustok_modules::ModuleLifecycleToggleCommand {
            tenant_id,
            module_slug: "seed_test".to_string(),
            enabled: true,
            expected_revision: 0,
            context: rustok_modules::ModuleCommandContext {
                actor_id,
                tenant_id: Some(tenant_id),
                trace_id: format!("installer:seed:{key}"),
                correlation_id: key,
                idempotency_key: key,
            },
        })
        .await
        .expect("record a prior command with verified test schema");
    ports
        .set_seed_module_enabled(tenant_id, "seed_test", true, "installer")
        .await
        .unwrap();
    let revision =
        rustok_modules::StaticTenantLifecycleStore::snapshot(&db, tenant_id, "seed_test")
            .await
            .unwrap();
    assert_eq!(
        revision.revision, 1,
        "replay must not create a second transition"
    );
    ports
        .set_seed_module_enabled(tenant_id, "seed_test", false, "installer")
        .await
        .unwrap();
    let error = ports
        .set_seed_module_enabled(tenant_id, "seed_test", true, "installer")
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("no longer has the requested enablement intent")
    );
    assert_eq!(
        rustok_modules::StaticTenantLifecycleStore::snapshot(&db, tenant_id, "seed_test")
            .await
            .unwrap()
            .revision,
        2
    );
}

#[tokio::test]
async fn verified_static_settings_normalize_fresh_seed_module_and_reject_mismatched_composition() {
    let db = setup_test_db_with_migrations::<Migrator>().await;
    let tenant_id = Uuid::new_v4();
    insert_tenant(&db, tenant_id).await;
    let registry = ModuleRegistry::new().register(SeedTestModule);
    let plan = test_plan("admin@example.invalid");
    let composition = plan.topology.composition.clone().unwrap();
    let schema = std::collections::HashMap::from([(
        "mode".to_owned(),
        rustok_settings::ModuleSettingSpec {
            value_type: "string".to_owned(),
            default: Some(serde_json::json!("standard")),
            ..Default::default()
        },
    )]);
    let schemas = std::collections::BTreeMap::from([("seed_test".to_owned(), Ok(schema))]);

    let mismatched = InstallerStaticModuleSettings::new(
        rustok_installer::InstallComposition {
            revision: composition.revision.clone(),
            hash: "b".repeat(64),
        },
        schemas.clone(),
    );
    let ports = SeaOrmInstallerBootstrapPorts::new(db.clone(), &registry, Vec::new());
    assert!(
        ports
            .with_static_settings_for_plan(&mismatched, &plan)
            .is_err()
    );

    let verified = InstallerStaticModuleSettings::new(composition, schemas);
    let ports = SeaOrmInstallerBootstrapPorts::new(db.clone(), &registry, Vec::new())
        .with_static_settings_for_plan(&verified, &plan)
        .unwrap();
    ports
        .set_seed_module_enabled(tenant_id, "seed_test", true, "installer")
        .await
        .unwrap();
    let row = db.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "SELECT settings FROM tenant_modules WHERE tenant_id = ?1 AND module_slug = 'seed_test'",
        vec![tenant_id.into()],
    )).await.unwrap().unwrap();
    let settings: serde_json::Value = row.try_get("", "settings").unwrap();
    assert_eq!(settings, serde_json::json!({"mode": "standard"}));
    ports
        .set_seed_module_enabled(tenant_id, "seed_test", true, "installer")
        .await
        .unwrap();
    assert_eq!(
        rustok_modules::StaticTenantLifecycleStore::snapshot(&db, tenant_id, "seed_test")
            .await
            .unwrap()
            .revision,
        1
    );
}

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use rustok_ai::order_status_reader::SharedAiOrderStatusReaderFactory;
use rustok_api::{
    HostRuntimeContext, Permission, PortActor, PortContext, PortError, PortErrorKind,
    module_policy::{
        ModuleEffectivePolicyDecisionView, ModuleEffectivePolicyReader,
        ModuleEffectivePolicyReaderError, ModuleEffectivePolicyView,
        SharedModuleEffectivePolicyReader,
    },
    tenant_rbac::{
        PersistedUserAuthority, PersistedUserAuthorityReader, SharedPersistedUserAuthorityReader,
    },
};
use rustok_core::ModuleRegistry;
use rustok_modules::{
    DatabaseActiveModuleCompositionReader, DatabaseStaticModuleSettingsReader, ModuleControlPlane,
};
use rustok_rbac::DatabasePersistedUserAuthorityReader;
use sea_orm::{ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement};
use uuid::Uuid;

struct TenantPolicy {
    order: AtomicBool,
    ai: AtomicBool,
}

#[async_trait::async_trait]
impl ModuleEffectivePolicyReader for TenantPolicy {
    async fn resolve(
        &self,
        _tenant_id: Uuid,
    ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
        Ok(ModuleEffectivePolicyView {
            policy_revision: "order-test".to_owned(),
            decisions: ["ai", "order"]
                .into_iter()
                .map(|slug| ModuleEffectivePolicyDecisionView {
                    module_slug: slug.to_owned(),
                    enabled: match slug {
                        "order" => self.order.load(Ordering::SeqCst),
                        _ => self.ai.load(Ordering::SeqCst),
                    },
                    selection_source:
                        rustok_api::ModuleEffectivePolicySelectionSource::ManifestDefault,
                    policy_revision: "order-test".to_owned(),
                    denial_reasons: vec![],
                })
                .collect(),
        })
    }
}

struct ScopeChangesDuringRead {
    original: SharedPersistedUserAuthorityReader,
    observations: AtomicUsize,
}

#[async_trait::async_trait]
impl PersistedUserAuthorityReader for ScopeChangesDuringRead {
    async fn read(
        &self,
        tenant_id: Uuid,
        user_id: Uuid,
        include_role: bool,
    ) -> Result<PersistedUserAuthority, PortError> {
        let mut authority = self
            .original
            .0
            .read(tenant_id, user_id, include_role)
            .await?;
        if self.observations.fetch_add(1, Ordering::SeqCst) > 0 {
            // The status query started under staff authority but the actor's
            // live scope narrowed before the result could leave the owner.
            authority.role_slug = Some("customer".into());
        }
        Ok(authority)
    }
}

fn context(tenant: Uuid, actor: PortActor) -> PortContext {
    PortContext::new(tenant.to_string(), actor, "en", "ai-order-test")
        .with_deadline(std::time::Duration::from_secs(3))
}

async fn insert_actor(db: &DatabaseConnection, tenant: Uuid, slug: &str) -> PortActor {
    let user = Uuid::new_v4();
    let role = Uuid::new_v4();
    let permission = Uuid::new_v4();
    for (sql, values) in [
        (
            "INSERT INTO permissions VALUES (?, ?, 'orders', 'read')",
            vec![permission.into(), tenant.into()],
        ),
        (
            "INSERT INTO role_permissions VALUES (?, ?)",
            vec![role.into(), permission.into()],
        ),
        (
            "INSERT INTO users (id, tenant_id) VALUES (?, ?)",
            vec![user.into(), tenant.into()],
        ),
        (
            "INSERT INTO roles VALUES (?, ?, ?)",
            vec![role.into(), tenant.into(), slug.to_owned().into()],
        ),
        (
            "INSERT INTO user_roles VALUES (?, ?)",
            vec![user.into(), role.into()],
        ),
    ] {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            sql,
            values,
        ))
        .await
        .unwrap();
    }
    PortActor::user(user.to_string())
}

#[tokio::test]
async fn registered_reader_requires_policy_and_returns_only_tenant_status() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    // Deliberately omit the locale, line item and Flex schemas. A status
    // projection must not read or require the full Order aggregate.
    db.execute_unprepared(
        "CREATE TABLE orders (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, status TEXT NOT NULL,
         paid_at TEXT, shipped_at TEXT, delivered_at TEXT, total_amount DECIMAL NOT NULL,
         private_metadata TEXT NOT NULL);
         CREATE TABLE tenants (id UUID PRIMARY KEY, is_active BOOLEAN NOT NULL DEFAULT TRUE);
         CREATE TABLE users (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, status TEXT NOT NULL DEFAULT 'active');
         CREATE TABLE roles (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, slug TEXT NOT NULL);
         CREATE TABLE user_roles (user_id UUID NOT NULL, role_id UUID NOT NULL);
         CREATE TABLE role_permissions (role_id UUID, permission_id UUID);
         CREATE TABLE permissions (id UUID, tenant_id UUID, resource TEXT, action TEXT);
         CREATE TABLE tenant_identity_keys (id UUID PRIMARY KEY);
         CREATE TABLE tenant_modules (allowed BOOLEAN NOT NULL DEFAULT TRUE, tenant_id UUID, module_slug TEXT, enabled BOOLEAN, settings TEXT);
         CREATE TABLE platform_state (id TEXT PRIMARY KEY, revision INTEGER, manifest_json TEXT,
            manifest_hash TEXT, updated_by TEXT, created_at TEXT, updated_at TEXT)",
    )
    .await
    .unwrap();
    let tenant = Uuid::new_v4();
    let order_id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO orders VALUES (?, ?, 'confirmed', '2026-01-01T10:00:00+00:00', NULL, NULL, 25.50, 'not for AI')",
        [order_id.into(), tenant.into()],
    ))
    .await
    .unwrap();

    let registry = ModuleRegistry::new()
        .register(rustok_ai::AiModule)
        .register(rustok_order::OrderModule);
    let mut extensions = crate::build_runtime_extensions(&registry).unwrap();
    assert!(crate::ai_order::register(&mut extensions).is_err());
    let actor = insert_actor(&db, tenant, "manager").await;
    let customer = insert_actor(&db, tenant, "customer").await;
    let foreign_tenant = Uuid::new_v4();
    let foreign_actor = insert_actor(&db, foreign_tenant, "manager").await;
    for id in [tenant, foreign_tenant] {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenants (id) VALUES (?)",
            [id.into()],
        ))
        .await
        .unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenant_identity_keys VALUES (?)",
            [id.into()],
        ))
        .await
        .unwrap();
    }
    let host = extensions.apply_to_host_runtime(HostRuntimeContext::new(db.clone()));
    let factory = host
        .shared_get::<SharedAiOrderStatusReaderFactory>()
        .unwrap();
    assert!((factory.0)(&host).is_none());
    let policy = Arc::new(TenantPolicy {
        order: AtomicBool::new(true),
        ai: AtomicBool::new(true),
    });
    let host = host.with_shared_value(SharedModuleEffectivePolicyReader(policy.clone()));
    assert!((factory.0)(&host).is_none());
    let host = host.with_shared_value(DatabaseStaticModuleSettingsReader::shared(db.clone()));
    assert!((factory.0)(&host).is_none());
    let host = host
        .with_shared_value(DatabaseActiveModuleCompositionReader::shared(db.clone()))
        .with_shared_value(DatabasePersistedUserAuthorityReader::shared(db.clone()));
    let reader = (factory.0)(&host).unwrap();
    let request = context(tenant, actor.clone());

    let denied = reader
        .read_order_status(request.clone(), &[], order_id)
        .await
        .unwrap_err();
    assert_eq!(denied.kind, PortErrorKind::Forbidden);
    let permissions = [Permission::ORDERS_MANAGE];
    let read = || reader.read_order_status(request.clone(), &permissions, order_id);
    assert_eq!(
        read().await.unwrap_err().code,
        "ai_order.composition_unavailable"
    );
    let manifest = |default_enabled: bool| {
        serde_json::json!({
            "modules": {"ai": {}, "order": {}},
            "settings": {"integration_defaults": {"ai.order_status": default_enabled}}
        })
    };
    let composition = ModuleControlPlane::new(db.clone()).composition();
    let mut old = manifest(true);
    old["modules"]["ai_order_connector"] = serde_json::json!({});
    let mut invalid = manifest(true);
    invalid["settings"]["integration_defaults"]["ai.order_status"] = serde_json::json!("true");
    for (snapshot, expected) in [
        (old, "ai_order.composition_incompatible"),
        (
            serde_json::json!({"modules":{"ai":{}}}),
            "ai_order.composition_incompatible",
        ),
        (invalid, "ai_order.profile_invalid"),
        (
            serde_json::json!({"modules":{"ai":{}, "order":{}}}),
            "ai_order.status_disabled",
        ),
    ] {
        composition
            .ensure_active_snapshot(&snapshot, "test")
            .await
            .unwrap();
        assert_eq!(read().await.unwrap_err().code, expected);
        db.execute_unprepared("DELETE FROM platform_state")
            .await
            .unwrap();
    }
    composition
        .ensure_active_snapshot(&manifest(true), "test")
        .await
        .unwrap();
    for old_intent in [Some(false), Some(true), None] {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenant_modules (tenant_id, module_slug, enabled, settings) VALUES (?, 'ai_order_connector', ?, '{}')",
            [tenant.into(), old_intent.into()],
        ))
        .await
        .unwrap();
        assert_eq!(
            read().await.unwrap_err().code,
            "ai_order.transition_required"
        );
        db.execute_unprepared("DELETE FROM tenant_modules")
            .await
            .unwrap();
    }
    let own_scope_only = reader
        .read_order_status(
            context(tenant, customer),
            &[Permission::ORDERS_READ, Permission::PRODUCTS_READ],
            order_id,
        )
        .await
        .unwrap_err();
    assert_eq!(own_scope_only.code, "ai_order.status_permission_denied");
    let invalid_actor = reader
        .read_order_status(
            context(tenant, PortActor::service("ai")),
            &[Permission::ORDERS_READ],
            order_id,
        )
        .await
        .unwrap_err();
    assert_eq!(invalid_actor.code, "ai_order.status_permission_denied");

    for enabled in [&policy.ai, &policy.order] {
        enabled.store(false, Ordering::SeqCst);
        let disabled = reader
            .read_order_status(request.clone(), &[Permission::ORDERS_READ], order_id)
            .await
            .unwrap_err();
        assert_eq!(disabled.code, "ai_order.owner_disabled");
        enabled.store(true, Ordering::SeqCst);
    }

    let set_intent = async |intent: &str| {
        db.execute_unprepared("DELETE FROM tenant_modules")
            .await
            .unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenant_modules (tenant_id, module_slug, enabled, settings) VALUES (?, 'ai', NULL, ?)",
            [
                tenant.into(),
                serde_json::json!({"order_status": intent})
                    .to_string()
                    .into(),
            ],
        ))
        .await
        .unwrap();
    };
    set_intent("disabled").await;
    policy.order.store(false, Ordering::SeqCst);
    assert_eq!(read().await.unwrap_err().code, "ai_order.owner_disabled");
    policy.order.store(true, Ordering::SeqCst);
    assert_eq!(read().await.unwrap_err().code, "ai_order.status_disabled");
    set_intent("bad").await;
    assert_eq!(read().await.unwrap_err().code, "ai_order.settings_invalid");
    set_intent("inherit").await;
    assert!(read().await.is_ok());
    let foreign = reader
        .read_order_status(
            context(foreign_tenant, foreign_actor),
            &permissions,
            order_id,
        )
        .await
        .unwrap_err();
    assert_eq!(foreign.code, "order.order_not_found");
    let status = reader
        .read_order_status(request.clone(), &permissions, order_id)
        .await
        .unwrap();
    assert_eq!(status.order_id, order_id);
    assert_eq!(status.status, "confirmed");
    assert_eq!(status.total_amount.normalize().to_string(), "25.5");
    assert!(status.paid && !status.shipped && !status.delivered);

    let projected = serde_json::to_value(status).unwrap();
    assert_eq!(projected.as_object().unwrap().len(), 6);
    assert!(projected.get("private_metadata").is_none());

    let changing = Arc::new(ScopeChangesDuringRead {
        original: DatabasePersistedUserAuthorityReader::shared(db.clone()),
        observations: AtomicUsize::new(0),
    });
    let revocation_host = host
        .clone()
        .with_shared_value(SharedPersistedUserAuthorityReader(changing.clone()));
    let revocation_reader = (factory.0)(&revocation_host).unwrap();
    assert_eq!(
        revocation_reader
            .read_order_status(request.clone(), &permissions, order_id)
            .await
            .unwrap_err()
            .code,
        "ai_order.status_permission_denied",
    );
    assert_eq!(changing.observations.load(Ordering::SeqCst), 2);

    db.execute_unprepared("DELETE FROM platform_state")
        .await
        .unwrap();
    composition
        .ensure_active_snapshot(&manifest(false), "test")
        .await
        .unwrap();
    assert_eq!(read().await.unwrap_err().code, "ai_order.status_disabled");
    set_intent("enabled").await;
    assert!(read().await.is_ok());
    let request_actor = Uuid::parse_str(&actor.id).unwrap();
    let change_role = |slug: &str| {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE roles SET slug = ? WHERE id IN (SELECT role_id FROM user_roles WHERE user_id = ?)",
            [slug.to_owned().into(), request_actor.into()],
        ))
    };
    change_role("customer").await.unwrap();
    assert_eq!(
        read().await.unwrap_err().code,
        "ai_order.status_permission_denied",
        "the live role restriction applies even if the admitted snapshot had tenant-wide scope"
    );
    let admitted_own = [Permission::ORDERS_READ];
    let original_own_request = request.clone().with_role("customer");
    assert_eq!(
        reader
            .read_order_status(original_own_request.clone(), &admitted_own, order_id)
            .await
            .unwrap_err()
            .code,
        "ai_order.status_permission_denied"
    );
    change_role("manager").await.unwrap();
    // A staff promotion or an agent-supplied staff role label cannot make an
    // originally own-scoped permission snapshot tenant-wide.
    for context in [original_own_request, request.clone().with_role("manager")] {
        assert_eq!(
            reader
                .read_order_status(context, &admitted_own, order_id)
                .await
                .unwrap_err()
                .code,
            "ai_order.status_permission_denied"
        );
    }
    assert!(read().await.is_ok());
    db.execute_unprepared("DELETE FROM role_permissions")
        .await
        .unwrap();
    assert_eq!(read().await.unwrap_err().kind, PortErrorKind::Forbidden);
}

#[test]
fn both_registered_owners_are_required() {
    for registry in [
        ModuleRegistry::new(),
        ModuleRegistry::new().register(rustok_ai::AiModule),
        ModuleRegistry::new().register(rustok_order::OrderModule),
    ] {
        let extensions = crate::build_runtime_extensions(&registry).unwrap();
        assert!(!extensions.contains::<SharedAiOrderStatusReaderFactory>());
    }
}

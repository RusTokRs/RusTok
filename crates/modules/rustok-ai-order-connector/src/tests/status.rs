use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use rust_decimal::Decimal;
use rustok_ai::order_status_reader::SharedAiOrderStatusReaderFactory;
use rustok_api::{
    HostRuntimeContext, Permission, PortActor, PortContext, PortErrorKind,
    module_policy::{
        ModuleEffectivePolicyDecisionView, ModuleEffectivePolicyReader,
        ModuleEffectivePolicyReaderError, ModuleEffectivePolicyView,
        SharedModuleEffectivePolicyReader,
    },
};
use rustok_core::{ModuleRuntimeExtensions, module::RusToKModule};
use sea_orm::{ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement};
use uuid::Uuid;

struct TenantPolicy {
    order: AtomicBool,
    connector: AtomicBool,
}

#[async_trait::async_trait]
impl ModuleEffectivePolicyReader for TenantPolicy {
    async fn resolve(
        &self,
        _tenant_id: Uuid,
    ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
        Ok(ModuleEffectivePolicyView {
            policy_revision: "order-test".to_owned(),
            decisions: ["ai", "order", "ai_order_connector"]
                .into_iter()
                .map(|slug| ModuleEffectivePolicyDecisionView {
                    module_slug: slug.to_owned(),
                    enabled: match slug {
                        "order" => self.order.load(Ordering::SeqCst),
                        "ai_order_connector" => self.connector.load(Ordering::SeqCst),
                        _ => true,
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

fn context(tenant: Uuid, actor: PortActor) -> PortContext {
    PortContext::new(tenant.to_string(), actor, "en", "ai-order-test")
        .with_deadline(std::time::Duration::from_secs(3))
}

async fn insert_actor(db: &DatabaseConnection, tenant: Uuid, slug: &str) -> PortActor {
    let user = Uuid::new_v4();
    let role = Uuid::new_v4();
    for (sql, values) in [
        (
            "INSERT INTO users VALUES (?, ?)",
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
         CREATE TABLE users (id UUID PRIMARY KEY, tenant_id UUID NOT NULL);
         CREATE TABLE roles (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, slug TEXT NOT NULL);
         CREATE TABLE user_roles (user_id UUID NOT NULL, role_id UUID NOT NULL)",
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

    let module = crate::AiOrderConnectorModule;
    let mut extensions = ModuleRuntimeExtensions::default();
    module.register_runtime_extensions(&mut extensions).unwrap();
    assert!(module.register_runtime_extensions(&mut extensions).is_err());
    let factory = extensions
        .get::<SharedAiOrderStatusReaderFactory>()
        .unwrap();
    let actor = insert_actor(&db, tenant, "manager").await;
    let customer = insert_actor(&db, tenant, "customer").await;
    let foreign_tenant = Uuid::new_v4();
    let foreign_actor = insert_actor(&db, foreign_tenant, "manager").await;
    let host = HostRuntimeContext::new(db);
    assert!((factory.0)(&host).is_none());
    let policy = Arc::new(TenantPolicy {
        order: AtomicBool::new(true),
        connector: AtomicBool::new(true),
    });
    let host = host.with_shared_value(SharedModuleEffectivePolicyReader(policy.clone()));
    let reader = (factory.0)(&host).unwrap();
    let request = context(tenant, actor.clone());

    let denied = reader
        .read_order_status(request.clone(), &[], order_id)
        .await
        .unwrap_err();
    assert_eq!(denied.kind, PortErrorKind::Forbidden);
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

    for enabled in [&policy.connector, &policy.order] {
        enabled.store(false, Ordering::SeqCst);
        let disabled = reader
            .read_order_status(request.clone(), &[Permission::ORDERS_READ], order_id)
            .await
            .unwrap_err();
        assert_eq!(disabled.code, "ai_order.connector_disabled");
        enabled.store(true, Ordering::SeqCst);
    }

    let foreign = reader
        .read_order_status(
            context(foreign_tenant, foreign_actor),
            &[Permission::ORDERS_READ],
            order_id,
        )
        .await
        .unwrap_err();
    assert_eq!(foreign.code, "order.order_not_found");
    let status = reader
        .read_order_status(request, &[Permission::ORDERS_READ], order_id)
        .await
        .unwrap();
    assert_eq!(status.order_id, order_id);
    assert_eq!(status.status, "confirmed");
    assert_eq!(status.total_amount, Decimal::new(2550, 2));
    assert!(status.paid && !status.shipped && !status.delivered);

    let projected = serde_json::to_value(status).unwrap();
    assert_eq!(projected.as_object().unwrap().len(), 6);
    assert!(projected.get("private_metadata").is_none());
}

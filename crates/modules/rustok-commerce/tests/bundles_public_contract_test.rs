//! Mounted Commerce consumes selected Bundles capabilities without a local owner schema.
use async_graphql::{EmptySubscription, Schema};
use rustok_api::{
    AuthContext, HostRuntimeContext, ModuleEffectivePolicyDecisionView,
    ModuleEffectivePolicySelectionSource, ModuleEffectivePolicyView, Permission, PortActor,
    PortContext, PortError, TenantContext,
    graphql::GraphqlRuntimeInputs,
    module_policy::{
        ModuleEffectivePolicyReader, ModuleEffectivePolicyReaderError,
        SharedModuleEffectivePolicyReader,
    },
};
use rustok_commerce::graphql::{CommerceMutation, CommerceQuery};
use rustok_product_bundles_ports::*;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

struct Enabled;
#[async_trait::async_trait]
impl ModuleEffectivePolicyReader for Enabled {
    async fn resolve(
        &self,
        _: Uuid,
    ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
        Ok(ModuleEffectivePolicyView {
            policy_revision: "bundles-fixture".into(),
            decisions: ["commerce", "product", "product_bundles"]
                .into_iter()
                .map(|slug| ModuleEffectivePolicyDecisionView {
                    module_slug: slug.into(),
                    enabled: true,
                    selection_source: ModuleEffectivePolicySelectionSource::TenantOverride,
                    policy_revision: "bundles-fixture".into(),
                    denial_reasons: Vec::new(),
                })
                .collect(),
        })
    }
}

struct SelectedBundles {
    bundle: BundleDto,
    item: BundleItemDto,
    reads: Mutex<Vec<PortContext>>,
    writes: Mutex<Vec<(String, PortContext)>>,
}
impl SelectedBundles {
    fn read(&self, ctx: PortContext) -> BundleDto {
        self.reads.lock().unwrap().push(ctx);
        self.bundle.clone()
    }
    fn write(&self, op: &str, ctx: PortContext) {
        self.writes.lock().unwrap().push((op.into(), ctx));
    }
}
#[async_trait::async_trait]
impl ProductBundlesReadPort for SelectedBundles {
    async fn get_bundle(
        &self,
        ctx: PortContext,
        id: Uuid,
        _: Option<String>,
    ) -> Result<BundleDto, PortError> {
        if id != self.bundle.id {
            return Err(PortError::not_found("test.not_found", "missing"));
        }
        Ok(self.read(ctx))
    }
    async fn get_bundle_by_slug(
        &self,
        ctx: PortContext,
        slug: String,
        _: Option<String>,
    ) -> Result<BundleDto, PortError> {
        assert_eq!(slug.trim().to_lowercase(), self.bundle.slug);
        Ok(self.read(ctx))
    }
    async fn list_bundles(
        &self,
        ctx: PortContext,
        filter: BundleFilter,
        page: u64,
        per_page: u64,
        _: Option<String>,
    ) -> Result<BundleListResponse, PortError> {
        assert_eq!(filter.owner_product_id, self.bundle.bundle_product_id);
        Ok(BundleListResponse {
            items: vec![self.read(ctx)],
            total: 1,
            page,
            per_page,
        })
    }
    async fn get_owned_bundle_for_product(
        &self,
        ctx: PortContext,
        product: Uuid,
        _: Option<String>,
    ) -> Result<Option<BundleDto>, PortError> {
        assert_eq!(Some(product), self.bundle.bundle_product_id);
        Ok(Some(self.read(ctx)))
    }
}
#[async_trait::async_trait]
impl ProductBundlesWritePort for SelectedBundles {
    async fn create_bundle(
        &self,
        ctx: PortContext,
        input: CreateBundleInput,
    ) -> Result<BundleDto, PortError> {
        assert_eq!(input.bundle_product_id, self.bundle.bundle_product_id);
        assert_eq!(input.slug, self.bundle.slug);
        self.write("create_bundle", ctx);
        Ok(self.bundle.clone())
    }
    async fn update_bundle(
        &self,
        ctx: PortContext,
        id: Uuid,
        input: UpdateBundleInput,
    ) -> Result<BundleDto, PortError> {
        assert_eq!(id, self.bundle.id);
        assert_eq!(input.bundle_product_id, Some(None));
        self.write("update_bundle", ctx);
        let mut result = self.bundle.clone();
        result.bundle_product_id = None;
        Ok(result)
    }
    async fn delete_bundle(&self, ctx: PortContext, id: Uuid) -> Result<(), PortError> {
        assert_eq!(id, self.bundle.id);
        self.write("delete_bundle", ctx);
        Ok(())
    }
    async fn add_bundle_item(
        &self,
        ctx: PortContext,
        bundle_id: Uuid,
        item: BundleItemInput,
    ) -> Result<BundleItemDto, PortError> {
        assert_eq!(bundle_id, self.bundle.id);
        assert_eq!(item.product_id, self.item.product_id);
        self.write("add_bundle_item", ctx);
        Ok(self.item.clone())
    }
    async fn remove_bundle_item(
        &self,
        ctx: PortContext,
        bundle_id: Uuid,
        item: Uuid,
    ) -> Result<(), PortError> {
        assert_eq!(bundle_id, self.bundle.id);
        assert_eq!(item, self.item.id);
        self.write("remove_bundle_item", ctx);
        Ok(())
    }
}

#[tokio::test]
async fn selected_bundle_reads_and_commands_and_absence() {
    let tenant_id = Uuid::new_v4();
    let user = Uuid::new_v4();
    let product = Uuid::new_v4();
    let component = Uuid::new_v4();
    let bundle = Uuid::new_v4();
    let item = Uuid::new_v4();
    let entry = BundleItemDto {
        id: item,
        bundle_id: bundle,
        product_id: component,
        variant_id: None,
        quantity: 1,
        is_optional: false,
        discount_rate: None,
        position: 2,
        created_at: Default::default(),
    };
    let selected = Arc::new(SelectedBundles {
        bundle: BundleDto {
            id: bundle,
            tenant_id,
            bundle_product_id: Some(product),
            slug: "kit".into(),
            name: "Kit".into(),
            description: None,
            bundle_type: "fixed".into(),
            status: "active".into(),
            discount_type: "none".into(),
            discount_value: Default::default(),
            metadata: serde_json::json!({}),
            translations: vec![],
            items: vec![entry.clone()],
            created_at: Default::default(),
            updated_at: Default::default(),
        },
        item: entry,
        reads: Mutex::new(vec![]),
        writes: Mutex::new(vec![]),
    });
    let read: Arc<dyn ProductBundlesReadPort> = selected.clone();
    let write: Arc<dyn ProductBundlesWritePort> = selected.clone();
    let tenant = TenantContext {
        id: tenant_id,
        name: "test".into(),
        slug: "test".into(),
        domain: None,
        settings: Default::default(),
        default_locale: "en".into(),
        is_active: true,
    };
    let auth = AuthContext {
        user_id: user,
        session_id: Uuid::new_v4(),
        tenant_id,
        permissions: vec![
            Permission::PRODUCTS_READ,
            Permission::PRODUCTS_UPDATE,
            Permission::PRODUCTS_MANAGE,
        ],
        scopes: vec![],
        client_id: None,
        grant_type: "session".into(),
    };
    let db = sea_orm::DatabaseConnection::default();
    let base = HostRuntimeContext::new(db.clone())
        .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(Enabled)))
        .with_shared_value(read.clone())
        .with_shared_value(write.clone());
    let make = |host: HostRuntimeContext| {
        Schema::build(
            CommerceQuery,
            CommerceMutation::default(),
            EmptySubscription,
        )
        .data(db.clone())
        .data(tenant.clone())
        .data(auth.clone())
        .data(GraphqlRuntimeInputs::new(host))
        .finish()
    };
    let schema = make(
        base.clone()
            .with_shared_value(Some(read))
            .with_shared_value(Some(write)),
    );
    let query = format!(
        r#"{{ bundle(id:"{bundle}") {{ id }} bundleBySlug(slug:" KIT ") {{ id }}
        bundles(filter:{{productId:"{product}"}},page:1,perPage:20) {{ items {{ id }} total }}
        productBundles(productId:"{product}") {{ id }} }}"#
    );
    let result = schema.execute(query.clone()).await;
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    let body = result.data.into_json().unwrap();
    for path in ["bundle", "bundleBySlug"] {
        assert_eq!(body[path]["id"], bundle.to_string());
    }
    assert_eq!(body["bundles"]["items"][0]["id"], bundle.to_string());
    assert_eq!(body["productBundles"][0]["id"], bundle.to_string());
    let missing = schema
        .execute(format!(r#"{{ bundle(id:"{}") {{ id }} }}"#, Uuid::new_v4()))
        .await;
    assert!(missing.errors.is_empty());
    assert!(missing.data.into_json().unwrap()["bundle"].is_null());
    let mutation = format!(
        r#"mutation {{
        createBundle(idempotencyKey:"stable",input:{{bundleProductId:"{product}",slug:"kit",name:"Kit"}}) {{ id }}
        updateBundle(idempotencyKey:"stable",id:"{bundle}",input:{{bundleProductId:null}}) {{ id }}
        addBundleItem(idempotencyKey:"stable",bundleId:"{bundle}",item:{{productId:"{component}"}}) {{ id }}
        removeBundleItem(idempotencyKey:"stable",bundleId:"{bundle}",itemId:"{item}")
        deleteBundle(idempotencyKey:"stable",id:"{bundle}")
    }}"#
    );
    let result = schema.execute(mutation.clone()).await;
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(
        result.data.into_json().unwrap()["addBundleItem"]["id"],
        item.to_string()
    );
    {
        let reads = selected.reads.lock().unwrap();
        assert_eq!(reads.len(), 4);
        assert!(
            reads
                .iter()
                .all(|ctx| ctx.tenant_id == tenant_id.to_string())
        );
        let writes = selected.writes.lock().unwrap();
        assert_eq!(writes.len(), 5);
        for (op, ctx) in writes.iter() {
            assert_eq!(ctx.actor, PortActor::user(user.to_string()));
            let subject = if op == "create_bundle" {
                None
            } else {
                Some(bundle)
            };
            assert_eq!(
                ctx.idempotency_key.as_deref(),
                Some(
                    scoped_caller_idempotency_key(tenant_id, user, op, subject, "stable").as_str()
                )
            );
        }
    }
    let absent = make(
        base.with_shared_value(None::<Arc<dyn ProductBundlesReadPort>>)
            .with_shared_value(None::<Arc<dyn ProductBundlesWritePort>>),
    );
    assert!(!absent.execute(query).await.errors.is_empty());
    assert!(!absent.execute(mutation).await.errors.is_empty());
    assert_eq!(selected.reads.lock().unwrap().len(), 4);
    assert_eq!(selected.writes.lock().unwrap().len(), 5);
}

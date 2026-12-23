//! Mounted Commerce consumes selected Relations capabilities without a local owner schema.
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
use rustok_product_relations_ports::*;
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
            policy_revision: "relations-fixture".into(),
            decisions: ["commerce", "product", "product_relations"]
                .into_iter()
                .map(|slug| ModuleEffectivePolicyDecisionView {
                    module_slug: slug.into(),
                    enabled: true,
                    selection_source: ModuleEffectivePolicySelectionSource::TenantOverride,
                    policy_revision: "relations-fixture".into(),
                    denial_reasons: Vec::new(),
                })
                .collect(),
        })
    }
}

struct SelectedRelations {
    item: ProductRelationDto,
    reads: Mutex<Vec<PortContext>>,
    writes: Mutex<Vec<PortContext>>,
}
#[async_trait::async_trait]
impl ProductRelationsReadPort for SelectedRelations {
    async fn list_relations(
        &self,
        context: PortContext,
        _: ListProductRelationsRequest,
    ) -> Result<Vec<ProductRelationDto>, PortError> {
        self.reads.lock().unwrap().push(context);
        Ok(vec![self.item.clone()])
    }
    async fn read_recommendations(
        &self,
        context: PortContext,
        request: ProductRecommendationsRequest,
    ) -> Result<ProductRecommendationsProjection, PortError> {
        self.reads.lock().unwrap().push(context);
        Ok(ProductRecommendationsProjection {
            tenant_id: self.item.tenant_id,
            product_id: request.product_id,
            related: vec![RelatedProductCard {
                id: self.item.related_product_id,
                title: "Selected related Product".into(),
                handle: "selected-related".into(),
                image: None,
                price_from: None,
            }],
            accessories: Vec::new(),
        })
    }
}
#[async_trait::async_trait]
impl ProductRelationsWritePort for SelectedRelations {
    async fn create_relation(
        &self,
        context: PortContext,
        input: CreateProductRelationInput,
    ) -> Result<ProductRelationDto, PortError> {
        assert_eq!(input.product_id, self.item.product_id);
        assert_eq!(input.related_product_id, self.item.related_product_id);
        self.writes.lock().unwrap().push(context);
        Ok(self.item.clone())
    }
    async fn update_relation(
        &self,
        _: PortContext,
        _: Uuid,
        _: UpdateProductRelationInput,
    ) -> Result<ProductRelationDto, PortError> {
        Err(PortError::invariant_violation(
            "test.unexpected",
            "Unexpected update",
        ))
    }
    async fn delete_relation(&self, _: PortContext, _: Uuid) -> Result<(), PortError> {
        Err(PortError::invariant_violation(
            "test.unexpected",
            "Unexpected delete",
        ))
    }
    async fn reorder_relations(
        &self,
        _: PortContext,
        _: ReorderProductRelationsInput,
    ) -> Result<Vec<ProductRelationDto>, PortError> {
        Err(PortError::invariant_violation(
            "test.unexpected",
            "Unexpected reorder",
        ))
    }
}

#[tokio::test]
async fn mounted_relations_queries_and_commands_use_selected_owner_and_refuse_explicit_absence() {
    let tenant_id = Uuid::new_v4();
    let user = Uuid::new_v4();
    let product = Uuid::new_v4();
    let target = Uuid::new_v4();
    let relation = Uuid::new_v4();
    let selected = Arc::new(SelectedRelations {
        item: ProductRelationDto {
            id: relation,
            tenant_id,
            product_id: product,
            related_product_id: target,
            relation_type: RelationType::Related,
            position: 0,
            metadata: serde_json::json!({}),
            created_at: Default::default(),
            updated_at: Default::default(),
        },
        reads: Mutex::new(Vec::new()),
        writes: Mutex::new(Vec::new()),
    });
    let read: Arc<dyn ProductRelationsReadPort> = selected.clone();
    let write: Arc<dyn ProductRelationsWritePort> = selected.clone();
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
        permissions: vec![Permission::PRODUCTS_READ, Permission::PRODUCTS_UPDATE],
        scopes: vec![],
        client_id: None,
        grant_type: "session".into(),
    };
    // A disconnected DB proves neither GraphQL endpoint can reconstruct a native owner.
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
        r#"{{ productRelations(productId:"{product}") {{ id position }} storefrontRelatedProducts(productId:"{product}") {{ id title }} }}"#
    );
    let result = schema.execute(query.clone()).await;
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    let body = result.data.into_json().unwrap();
    assert_eq!(body["productRelations"][0]["id"], relation.to_string());
    assert_eq!(
        body["storefrontRelatedProducts"][0]["title"],
        "Selected related Product"
    );
    let mutation = format!(
        r#"mutation {{ addProductRelation(idempotencyKey:"stable-relation-key", input:{{productId:"{product}",relatedProductId:"{target}",relationType:RELATED}}) {{ id }} }}"#
    );
    let result = schema.execute(mutation.clone()).await;
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(
        result.data.into_json().unwrap()["addProductRelation"]["id"],
        relation.to_string()
    );

    {
        let reads = selected.reads.lock().unwrap();
        assert_eq!(reads.len(), 2);
        assert!(
            reads
                .iter()
                .all(|ctx| ctx.tenant_id == tenant_id.to_string())
        );
        let writes = selected.writes.lock().unwrap();
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].actor, PortActor::user(user.to_string()));
        assert_eq!(
            writes[0].idempotency_key.as_deref(),
            Some(
                scoped_caller_idempotency_key(
                    tenant_id,
                    user,
                    "add_product_relation",
                    None,
                    "stable-relation-key"
                )
                .as_str()
            )
        );
    }

    let absent = make(
        base.with_shared_value(None::<Arc<dyn ProductRelationsReadPort>>)
            .with_shared_value(None::<Arc<dyn ProductRelationsWritePort>>),
    );
    assert!(!absent.execute(query).await.errors.is_empty());
    assert!(!absent.execute(mutation).await.errors.is_empty());
    assert_eq!(selected.reads.lock().unwrap().len(), 2);
    assert_eq!(selected.writes.lock().unwrap().len(), 1);
}

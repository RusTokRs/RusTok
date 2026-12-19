use async_trait::async_trait;
use rustok_api::{PortCallPolicy, PortContext, PortError, PortErrorKind};
use rustok_outbox_storage::idempotency;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::CommerceError;
use crate::services::{
    AttributeDefinitionResult, BindCategoryAttributeInput, BindSchemaAttributeInput,
    CatalogCategoryPlacementRecord, CatalogCategoryRecord, CreateCatalogCategoryInput,
    CreateCategoryAttributeGroupInput, CreateProductAttributeInput,
    CreateProductAttributeOptionInput, CreateProductAttributeSchemaGroupInput,
    CreateProductAttributeSchemaInput, MoveCatalogCategoryInput, ProductAttributeGroupRecord,
    ProductAttributeOptionRecord, ProductAttributeRecord, ProductAttributeSchemaRecord,
    ProductAttributeValuePatch, ProductAttributeValueRecord, ProductCatalogSchemaService,
    SetCategorySchemaModeInput, UpdateAttributeDefinitionInput, UpdateCatalogCategoryCopyInput,
    is_terminal_product_failure, with_product_operation_receipt,
};

/// Namespace of caller-scoped owner idempotency keys for Product mutations.
///
/// The mounted GraphQL resolvers and the Product Admin native server functions derive keys
/// through [`scoped_caller_idempotency_key`], so a native attempt and its GraphQL fallback
/// for one logical operation reach the owner with the same receipt identity.
pub const PRODUCT_CALLER_IDEMPOTENCY_NAMESPACE: &str = "commerce-graphql-product";

/// Derives the owner idempotency key for a caller-supplied key.
///
/// The digest binds tenant, actor, operation, optional product, and the trimmed caller key.
/// This deployed Product namespace deliberately retains its original digest framing: receipt keys
/// are durable, so changing their formula would orphan in-flight and replayable Product receipts
/// after an upgrade. A transition to a new framing must support both receipt identities atomically,
/// rather than silently replacing this formula. Callers must validate the caller key (non-empty,
/// bounded length) before calling this.
pub fn scoped_caller_idempotency_key(
    tenant_id: Uuid,
    user_id: Uuid,
    operation: &str,
    product_id: Option<Uuid>,
    caller_key: &str,
) -> String {
    let mut digest = Sha256::new();
    digest.update(tenant_id.as_bytes());
    digest.update(user_id.as_bytes());
    digest.update(operation.as_bytes());
    if let Some(product_id) = product_id {
        digest.update(product_id.as_bytes());
    }
    digest.update(caller_key.trim().as_bytes());
    format!(
        "{PRODUCT_CALLER_IDEMPOTENCY_NAMESPACE}:{operation}:{}",
        hex::encode(digest.finalize())
    )
}

/// Transport-neutral owner boundary for Product catalog schema writes.
///
/// Every call requires `PortCallPolicy::write()`, including a non-empty caller-owned
/// idempotency identity and deadline. Consumers must receive this capability from host
/// composition rather than constructing `ProductCatalogSchemaService` directly.
///
/// The embedded adapter durably binds all fourteen mounted Product schema writes to the
/// shared owner-operation receipt ledger. Receipt completion is committed in the same
/// Product transaction as schema/EAV rows and outbox publication using the actual result
/// recorded by the owner write method. Attribute-value writes capture their exact
/// completed projection from that active owner transaction before commit.
#[async_trait]
pub trait ProductCatalogSchemaWritePort: Send + Sync {
    /// Presentation update / reversible archive / restore of a canonical dictionary row.
    async fn update_attribute_definition(
        &self,
        context: PortContext,
        input: UpdateAttributeDefinitionInput,
    ) -> Result<AttributeDefinitionResult, PortError>;

    async fn create_attribute(
        &self,
        context: PortContext,
        input: CreateProductAttributeInput,
    ) -> Result<ProductAttributeRecord, PortError>;

    async fn create_attribute_option(
        &self,
        context: PortContext,
        input: CreateProductAttributeOptionInput,
    ) -> Result<ProductAttributeOptionRecord, PortError>;

    async fn create_category(
        &self,
        context: PortContext,
        input: CreateCatalogCategoryInput,
    ) -> Result<CatalogCategoryRecord, PortError>;

    async fn delete_category(
        &self,
        _context: PortContext,
        _input: crate::services::DeleteCatalogCategoryInput,
    ) -> Result<bool, PortError> {
        Err(PortError::unavailable(
            "product.category_delete_unavailable",
            "product category deletion is unavailable",
        ))
    }

    async fn update_category_seo(
        &self,
        _context: PortContext,
        _input: crate::services::UpdateCatalogCategorySeoInput,
    ) -> Result<crate::services::CatalogCategorySeoSnapshot, PortError> {
        Err(PortError::unavailable(
            "product.category_seo_unavailable",
            "product category SEO is unavailable",
        ))
    }

    async fn update_category_copy(
        &self,
        _context: PortContext,
        _input: UpdateCatalogCategoryCopyInput,
    ) -> Result<crate::ports::ProductTaxonomyCategoryCopySnapshot, PortError> {
        Err(PortError::unavailable(
            "product.category_copy_unavailable",
            "product category copy is unavailable",
        ))
    }

    async fn move_category(
        &self,
        _context: PortContext,
        _input: MoveCatalogCategoryInput,
    ) -> Result<CatalogCategoryPlacementRecord, PortError> {
        Err(PortError::unavailable(
            "product.category_move_unavailable",
            "product category move is unavailable",
        ))
    }

    async fn create_schema(
        &self,
        context: PortContext,
        input: CreateProductAttributeSchemaInput,
    ) -> Result<ProductAttributeSchemaRecord, PortError>;

    async fn create_schema_group(
        &self,
        context: PortContext,
        input: CreateProductAttributeSchemaGroupInput,
    ) -> Result<ProductAttributeGroupRecord, PortError>;

    async fn create_category_group(
        &self,
        context: PortContext,
        input: CreateCategoryAttributeGroupInput,
    ) -> Result<ProductAttributeGroupRecord, PortError>;

    async fn set_category_schema_mode(
        &self,
        context: PortContext,
        input: SetCategorySchemaModeInput,
    ) -> Result<(), PortError>;

    async fn bind_schema_attribute(
        &self,
        context: PortContext,
        input: BindSchemaAttributeInput,
    ) -> Result<(), PortError>;

    async fn bind_category_attribute(
        &self,
        context: PortContext,
        input: BindCategoryAttributeInput,
    ) -> Result<(), PortError>;

    async fn save_product_attribute_values(
        &self,
        context: PortContext,
        product_id: Uuid,
        locale: String,
        patches: Vec<ProductAttributeValuePatch>,
    ) -> Result<Vec<ProductAttributeValueRecord>, PortError>;

    async fn clear_detached_product_attribute_values(
        &self,
        context: PortContext,
        product_id: Uuid,
        locale: String,
        attribute_ids: Vec<Uuid>,
    ) -> Result<Vec<ProductAttributeValueRecord>, PortError>;

    async fn save_variant_attribute_values(
        &self,
        _context: PortContext,
        _variant_id: Uuid,
        _locale: String,
        _patches: Vec<ProductAttributeValuePatch>,
    ) -> Result<Vec<ProductAttributeValueRecord>, PortError> {
        Err(PortError::unavailable(
            "product.variant_attribute_values_unavailable",
            "product variant attribute values are unavailable",
        ))
    }

    async fn clear_detached_variant_attribute_values(
        &self,
        _context: PortContext,
        _variant_id: Uuid,
        _locale: String,
        _attribute_ids: Vec<Uuid>,
    ) -> Result<Vec<ProductAttributeValueRecord>, PortError> {
        Err(PortError::unavailable(
            "product.variant_attribute_values_unavailable",
            "product variant attribute values are unavailable",
        ))
    }
}

#[async_trait]
impl ProductCatalogSchemaWritePort for ProductCatalogSchemaService {
    async fn update_attribute_definition(
        &self,
        context: PortContext,
        input: UpdateAttributeDefinitionInput,
    ) -> Result<AttributeDefinitionResult, PortError> {
        let operation = "update_attribute_definition";
        let (tenant_id, actor_id) = schema_write_scope(&context, operation)?;
        if context.locale != input.locale {
            return Err(schema_context_error(
                &context,
                operation,
                PortError::validation(
                    "product.schema_locale_mismatch",
                    "Frozen definition locale does not match its call context",
                ),
            ));
        }
        // Locale belongs to the immutable dictionary command, not the current browser header.
        let request = serde_json::json!({ "actor": &context.actor, "input": &input });
        let lease =
            match admit_schema_operation(self, &context, tenant_id, operation, &request).await? {
                idempotency::Admission::Run(lease) => lease,
                idempotency::Admission::Replay(value) => {
                    return decode_schema_receipt(&context, operation, value);
                }
                idempotency::Admission::ReplayError(error) => return Err(error),
            };
        let result = with_product_operation_receipt(
            lease,
            self.update_attribute_definition(tenant_id, actor_id, input),
        )
        .await;
        finish_receipted_schema_write(self, &context, operation, lease, result).await
    }

    async fn create_attribute(
        &self,
        context: PortContext,
        input: CreateProductAttributeInput,
    ) -> Result<ProductAttributeRecord, PortError> {
        let operation = "create_attribute";
        let (tenant_id, actor_id) = schema_write_scope(&context, operation)?;
        let request = serde_json::json!({ "actor": &context.actor, "input": &input });
        let lease =
            match admit_schema_operation(self, &context, tenant_id, operation, &request).await? {
                idempotency::Admission::Run(lease) => lease,
                idempotency::Admission::Replay(value) => {
                    return decode_schema_receipt(&context, operation, value);
                }
                idempotency::Admission::ReplayError(error) => return Err(error),
            };
        let result = with_product_operation_receipt(
            lease,
            self.create_attribute(tenant_id, actor_id, input),
        )
        .await;
        finish_receipted_schema_write(self, &context, operation, lease, result).await
    }

    async fn create_attribute_option(
        &self,
        context: PortContext,
        input: CreateProductAttributeOptionInput,
    ) -> Result<ProductAttributeOptionRecord, PortError> {
        let operation = "create_attribute_option";
        let (tenant_id, actor_id) = schema_write_scope(&context, operation)?;
        let request = serde_json::json!({ "actor": &context.actor, "input": &input });
        let lease =
            match admit_schema_operation(self, &context, tenant_id, operation, &request).await? {
                idempotency::Admission::Run(lease) => lease,
                idempotency::Admission::Replay(value) => {
                    return decode_schema_receipt(&context, operation, value);
                }
                idempotency::Admission::ReplayError(error) => return Err(error),
            };
        let result = with_product_operation_receipt(
            lease,
            self.create_attribute_option(tenant_id, actor_id, input),
        )
        .await;
        finish_receipted_schema_write(self, &context, operation, lease, result).await
    }

    async fn create_category(
        &self,
        context: PortContext,
        input: CreateCatalogCategoryInput,
    ) -> Result<CatalogCategoryRecord, PortError> {
        let operation = "create_category";
        let (tenant_id, actor_id) = schema_write_scope(&context, operation)?;
        let request = serde_json::json!({ "actor": &context.actor, "input": &input });
        let lease =
            match admit_schema_operation(self, &context, tenant_id, operation, &request).await? {
                idempotency::Admission::Run(lease) => lease,
                idempotency::Admission::Replay(value) => {
                    return decode_schema_receipt(&context, operation, value);
                }
                idempotency::Admission::ReplayError(error) => return Err(error),
            };
        let result =
            with_product_operation_receipt(lease, self.create_category(tenant_id, actor_id, input))
                .await;
        finish_receipted_schema_write(self, &context, operation, lease, result).await
    }

    async fn delete_category(
        &self,
        context: PortContext,
        input: crate::services::DeleteCatalogCategoryInput,
    ) -> Result<bool, PortError> {
        let operation = "delete_category";
        let (tenant_id, actor_id) = schema_write_scope(&context, operation)?;
        let request = serde_json::json!({ "actor": &context.actor, "input": &input });
        let lease =
            match admit_schema_operation(self, &context, tenant_id, operation, &request).await? {
                idempotency::Admission::Run(lease) => lease,
                idempotency::Admission::Replay(value) => {
                    return decode_schema_receipt(&context, operation, value);
                }
                idempotency::Admission::ReplayError(error) => return Err(error),
            };
        let result =
            with_product_operation_receipt(lease, self.delete_category(tenant_id, actor_id, input))
                .await;
        finish_receipted_schema_write(self, &context, operation, lease, result).await
    }

    async fn update_category_seo(
        &self,
        context: PortContext,
        input: crate::services::UpdateCatalogCategorySeoInput,
    ) -> Result<crate::services::CatalogCategorySeoSnapshot, PortError> {
        let operation = "update_category_seo";
        let (tenant_id, actor_id) = schema_write_scope(&context, operation)?;
        let request = serde_json::json!({ "actor": &context.actor, "input": &input });
        let lease =
            match admit_schema_operation(self, &context, tenant_id, operation, &request).await? {
                idempotency::Admission::Run(lease) => lease,
                idempotency::Admission::Replay(value) => {
                    return decode_schema_receipt(&context, operation, value);
                }
                idempotency::Admission::ReplayError(error) => return Err(error),
            };
        let result = with_product_operation_receipt(
            lease,
            self.update_category_seo(tenant_id, actor_id, input),
        )
        .await;
        finish_receipted_schema_write(self, &context, operation, lease, result).await
    }

    async fn update_category_copy(
        &self,
        context: PortContext,
        input: UpdateCatalogCategoryCopyInput,
    ) -> Result<crate::ports::ProductTaxonomyCategoryCopySnapshot, PortError> {
        let operation = "update_category_copy";
        let (tenant_id, actor_id) = schema_write_scope(&context, operation)?;
        let request = serde_json::json!({ "actor": &context.actor, "input": &input });
        let lease =
            match admit_schema_operation(self, &context, tenant_id, operation, &request).await? {
                idempotency::Admission::Run(lease) => lease,
                idempotency::Admission::Replay(value) => {
                    return decode_schema_receipt(&context, operation, value);
                }
                idempotency::Admission::ReplayError(error) => return Err(error),
            };
        let result = with_product_operation_receipt(
            lease,
            self.update_category_copy(tenant_id, actor_id, input),
        )
        .await;
        finish_receipted_schema_write(self, &context, operation, lease, result).await
    }

    async fn move_category(
        &self,
        context: PortContext,
        input: MoveCatalogCategoryInput,
    ) -> Result<CatalogCategoryPlacementRecord, PortError> {
        let operation = "move_category";
        let (tenant_id, actor_id) = schema_write_scope(&context, operation)?;
        let request = serde_json::json!({ "actor": &context.actor, "input": &input });
        let lease =
            match admit_schema_operation(self, &context, tenant_id, operation, &request).await? {
                idempotency::Admission::Run(lease) => lease,
                idempotency::Admission::Replay(value) => {
                    return decode_schema_receipt(&context, operation, value);
                }
                idempotency::Admission::ReplayError(error) => return Err(error),
            };
        let result =
            with_product_operation_receipt(lease, self.move_category(tenant_id, actor_id, input))
                .await;
        finish_receipted_schema_write(self, &context, operation, lease, result).await
    }

    async fn create_schema(
        &self,
        context: PortContext,
        input: CreateProductAttributeSchemaInput,
    ) -> Result<ProductAttributeSchemaRecord, PortError> {
        let operation = "create_schema";
        let (tenant_id, actor_id) = schema_write_scope(&context, operation)?;
        let request = serde_json::json!({ "actor": &context.actor, "input": &input });
        let lease =
            match admit_schema_operation(self, &context, tenant_id, operation, &request).await? {
                idempotency::Admission::Run(lease) => lease,
                idempotency::Admission::Replay(value) => {
                    return decode_schema_receipt(&context, operation, value);
                }
                idempotency::Admission::ReplayError(error) => return Err(error),
            };
        let result =
            with_product_operation_receipt(lease, self.create_schema(tenant_id, actor_id, input))
                .await;
        finish_receipted_schema_write(self, &context, operation, lease, result).await
    }

    async fn create_schema_group(
        &self,
        context: PortContext,
        input: CreateProductAttributeSchemaGroupInput,
    ) -> Result<ProductAttributeGroupRecord, PortError> {
        let operation = "create_schema_group";
        let (tenant_id, actor_id) = schema_write_scope(&context, operation)?;
        let request = serde_json::json!({ "actor": &context.actor, "input": &input });
        let lease =
            match admit_schema_operation(self, &context, tenant_id, operation, &request).await? {
                idempotency::Admission::Run(lease) => lease,
                idempotency::Admission::Replay(value) => {
                    return decode_schema_receipt(&context, operation, value);
                }
                idempotency::Admission::ReplayError(error) => return Err(error),
            };
        let result = with_product_operation_receipt(
            lease,
            self.create_schema_group(tenant_id, actor_id, input),
        )
        .await;
        finish_receipted_schema_write(self, &context, operation, lease, result).await
    }

    async fn create_category_group(
        &self,
        context: PortContext,
        input: CreateCategoryAttributeGroupInput,
    ) -> Result<ProductAttributeGroupRecord, PortError> {
        let operation = "create_category_group";
        let (tenant_id, actor_id) = schema_write_scope(&context, operation)?;
        let request = serde_json::json!({ "actor": &context.actor, "input": &input });
        let lease =
            match admit_schema_operation(self, &context, tenant_id, operation, &request).await? {
                idempotency::Admission::Run(lease) => lease,
                idempotency::Admission::Replay(value) => {
                    return decode_schema_receipt(&context, operation, value);
                }
                idempotency::Admission::ReplayError(error) => return Err(error),
            };
        let result = with_product_operation_receipt(
            lease,
            self.create_category_group(tenant_id, actor_id, input),
        )
        .await;
        finish_receipted_schema_write(self, &context, operation, lease, result).await
    }

    async fn set_category_schema_mode(
        &self,
        context: PortContext,
        input: SetCategorySchemaModeInput,
    ) -> Result<(), PortError> {
        let operation = "set_category_schema_mode";
        let (tenant_id, actor_id) = schema_write_scope(&context, operation)?;
        let request = serde_json::json!({ "actor": &context.actor, "input": &input });
        let lease =
            match admit_schema_operation(self, &context, tenant_id, operation, &request).await? {
                idempotency::Admission::Run(lease) => lease,
                idempotency::Admission::Replay(value) => {
                    return decode_schema_receipt(&context, operation, value);
                }
                idempotency::Admission::ReplayError(error) => return Err(error),
            };
        let result = with_product_operation_receipt(
            lease,
            self.set_category_schema_mode(tenant_id, actor_id, input),
        )
        .await;
        finish_receipted_schema_write(self, &context, operation, lease, result).await
    }

    async fn bind_schema_attribute(
        &self,
        context: PortContext,
        input: BindSchemaAttributeInput,
    ) -> Result<(), PortError> {
        let operation = "bind_schema_attribute";
        let (tenant_id, actor_id) = schema_write_scope(&context, operation)?;
        let request = serde_json::json!({ "actor": &context.actor, "input": &input });
        let lease =
            match admit_schema_operation(self, &context, tenant_id, operation, &request).await? {
                idempotency::Admission::Run(lease) => lease,
                idempotency::Admission::Replay(value) => {
                    return decode_schema_receipt(&context, operation, value);
                }
                idempotency::Admission::ReplayError(error) => return Err(error),
            };
        let result = with_product_operation_receipt(
            lease,
            self.bind_schema_attribute(tenant_id, actor_id, input),
        )
        .await;
        finish_receipted_schema_write(self, &context, operation, lease, result).await
    }

    async fn bind_category_attribute(
        &self,
        context: PortContext,
        input: BindCategoryAttributeInput,
    ) -> Result<(), PortError> {
        let operation = "bind_category_attribute";
        let (tenant_id, actor_id) = schema_write_scope(&context, operation)?;
        let request = serde_json::json!({ "actor": &context.actor, "input": &input });
        let lease =
            match admit_schema_operation(self, &context, tenant_id, operation, &request).await? {
                idempotency::Admission::Run(lease) => lease,
                idempotency::Admission::Replay(value) => {
                    return decode_schema_receipt(&context, operation, value);
                }
                idempotency::Admission::ReplayError(error) => return Err(error),
            };
        let result = with_product_operation_receipt(
            lease,
            self.bind_category_attribute(tenant_id, actor_id, input),
        )
        .await;
        finish_receipted_schema_write(self, &context, operation, lease, result).await
    }

    async fn save_product_attribute_values(
        &self,
        context: PortContext,
        product_id: Uuid,
        locale: String,
        patches: Vec<ProductAttributeValuePatch>,
    ) -> Result<Vec<ProductAttributeValueRecord>, PortError> {
        let operation = "save_product_attribute_values";
        let (tenant_id, actor_id) = schema_write_scope(&context, operation)?;
        let request = serde_json::json!({
            "actor": &context.actor,
            "product_id": product_id,
            "locale": &locale,
            "patches": &patches,
        });
        let lease =
            match admit_schema_operation(self, &context, tenant_id, operation, &request).await? {
                idempotency::Admission::Run(lease) => lease,
                idempotency::Admission::Replay(value) => {
                    return decode_schema_receipt(&context, operation, value);
                }
                idempotency::Admission::ReplayError(error) => return Err(error),
            };
        let result = with_product_operation_receipt(
            lease,
            self.save_product_attribute_values(tenant_id, actor_id, product_id, &locale, patches),
        )
        .await;
        finish_receipted_schema_write(self, &context, operation, lease, result).await
    }

    async fn clear_detached_product_attribute_values(
        &self,
        context: PortContext,
        product_id: Uuid,
        locale: String,
        attribute_ids: Vec<Uuid>,
    ) -> Result<Vec<ProductAttributeValueRecord>, PortError> {
        let operation = "clear_detached_product_attribute_values";
        let (tenant_id, actor_id) = schema_write_scope(&context, operation)?;
        let request = serde_json::json!({
            "actor": &context.actor,
            "product_id": product_id,
            "locale": &locale,
            "attribute_ids": &attribute_ids,
        });
        let lease =
            match admit_schema_operation(self, &context, tenant_id, operation, &request).await? {
                idempotency::Admission::Run(lease) => lease,
                idempotency::Admission::Replay(value) => {
                    return decode_schema_receipt(&context, operation, value);
                }
                idempotency::Admission::ReplayError(error) => return Err(error),
            };
        let result = with_product_operation_receipt(
            lease,
            self.clear_detached_product_attribute_values(
                tenant_id,
                actor_id,
                product_id,
                &locale,
                attribute_ids,
            ),
        )
        .await;
        finish_receipted_schema_write(self, &context, operation, lease, result).await
    }

    async fn save_variant_attribute_values(
        &self,
        context: PortContext,
        variant_id: Uuid,
        locale: String,
        patches: Vec<ProductAttributeValuePatch>,
    ) -> Result<Vec<ProductAttributeValueRecord>, PortError> {
        let operation = "save_variant_attribute_values";
        let (tenant_id, actor_id) = schema_write_scope(&context, operation)?;
        let request = serde_json::json!({
            "actor": &context.actor,
            "variant_id": variant_id,
            "locale": &locale,
            "patches": &patches,
        });
        let lease =
            match admit_schema_operation(self, &context, tenant_id, operation, &request).await? {
                idempotency::Admission::Run(lease) => lease,
                idempotency::Admission::Replay(value) => {
                    return decode_schema_receipt(&context, operation, value);
                }
                idempotency::Admission::ReplayError(error) => return Err(error),
            };
        let result = with_product_operation_receipt(
            lease,
            self.save_variant_attribute_values(tenant_id, actor_id, variant_id, &locale, patches),
        )
        .await;
        finish_receipted_schema_write(self, &context, operation, lease, result).await
    }

    async fn clear_detached_variant_attribute_values(
        &self,
        context: PortContext,
        variant_id: Uuid,
        locale: String,
        attribute_ids: Vec<Uuid>,
    ) -> Result<Vec<ProductAttributeValueRecord>, PortError> {
        let operation = "clear_detached_variant_attribute_values";
        let (tenant_id, actor_id) = schema_write_scope(&context, operation)?;
        let request = serde_json::json!({
            "actor": &context.actor,
            "variant_id": variant_id,
            "locale": &locale,
            "attribute_ids": &attribute_ids,
        });
        let lease =
            match admit_schema_operation(self, &context, tenant_id, operation, &request).await? {
                idempotency::Admission::Run(lease) => lease,
                idempotency::Admission::Replay(value) => {
                    return decode_schema_receipt(&context, operation, value);
                }
                idempotency::Admission::ReplayError(error) => return Err(error),
            };
        let result = with_product_operation_receipt(
            lease,
            self.clear_detached_variant_attribute_values(
                tenant_id,
                actor_id,
                variant_id,
                &locale,
                attribute_ids,
            ),
        )
        .await;
        finish_receipted_schema_write(self, &context, operation, lease, result).await
    }
}

async fn admit_schema_operation<T: Serialize>(
    service: &ProductCatalogSchemaService,
    context: &PortContext,
    tenant_id: Uuid,
    operation: &'static str,
    request: &T,
) -> Result<idempotency::Admission, PortError> {
    let idempotency_key = context.idempotency_key.as_deref().unwrap_or_default();
    service
        .admit_schema_operation_receipt(tenant_id, idempotency_key, operation, request)
        .await
        .map_err(|error| schema_receipt_error(context, operation, error))
}

async fn finish_receipted_schema_write<T>(
    service: &ProductCatalogSchemaService,
    context: &PortContext,
    operation: &'static str,
    lease: idempotency::Lease,
    result: std::result::Result<T, CommerceError>,
) -> Result<T, PortError> {
    match result {
        Ok(value) => Ok(value),
        Err(error) => {
            let port_error = schema_write_error(context, operation, error);
            if is_terminal_product_failure(&port_error)
                && let Err(receipt_error) = service
                    .fail_schema_operation_receipt(lease, &port_error)
                    .await
            {
                tracing::error!(
                    correlation_id = %context.correlation_id,
                    tenant_id = %context.tenant_id,
                    operation,
                    operation_id = %lease.operation_id,
                    internal_code = %receipt_error.code,
                    retryable = receipt_error.retryable,
                    "failed to persist Product schema terminal failure receipt"
                );
                // A stale lease or failed finalization means the terminal owner error was not
                // durably recorded. Return the receipt error so callers retry with the same
                // key and observe the eventual replay or reclaim outcome instead of being
                // told a non-durable terminal result.
                return Err(schema_receipt_error(context, operation, receipt_error));
            }
            Err(port_error)
        }
    }
}

fn decode_schema_receipt<T: DeserializeOwned>(
    context: &PortContext,
    operation: &'static str,
    value: serde_json::Value,
) -> Result<T, PortError> {
    serde_json::from_value(value).map_err(|_| {
        tracing::error!(
            correlation_id = %context.correlation_id,
            tenant_id = %context.tenant_id,
            operation,
            "failed to decode Product schema owner receipt replay"
        );
        PortError::invariant_violation(
            "product.schema_receipt_corrupt",
            "product schema operation could not be completed safely",
        )
    })
}

fn schema_receipt_error(
    context: &PortContext,
    operation: &'static str,
    error: PortError,
) -> PortError {
    tracing::error!(
        correlation_id = %context.correlation_id,
        tenant_id = %context.tenant_id,
        operation,
        internal_code = %error.code,
        retryable = error.retryable,
        "Product schema owner receipt operation failed"
    );

    match error.kind {
        PortErrorKind::Validation => PortError::validation(
            "product.schema_idempotency_invalid",
            "product schema idempotency request is invalid",
        ),
        PortErrorKind::Conflict => PortError::conflict(
            "product.schema_idempotency_conflict",
            "product schema idempotency key conflicts with an earlier request",
        ),
        PortErrorKind::Unavailable | PortErrorKind::Timeout => PortError::unavailable(
            "product.schema_receipt_unavailable",
            "product schema receipt storage is temporarily unavailable",
        ),
        PortErrorKind::Forbidden => PortError::forbidden(
            "product.schema_receipt_forbidden",
            "product schema receipt access is denied",
        ),
        PortErrorKind::NotFound | PortErrorKind::InvariantViolation => {
            PortError::invariant_violation(
                "product.schema_receipt_invariant",
                "product schema operation could not be completed safely",
            )
        }
    }
}

/// Owner-side authorization for schema writes.
///
/// Transports check `products:manage` before calling the port; the owner repeats the check from
/// the caller claims so an in-process caller cannot bypass it.
fn require_products_manage_claim(
    context: &PortContext,
    operation: &'static str,
) -> Result<(), PortError> {
    let required = rustok_api::Permission::PRODUCTS_MANAGE.to_string();
    if context.claims.iter().any(|claim| claim == &required) {
        return Ok(());
    }
    tracing::warn!(
        correlation_id = %context.correlation_id,
        tenant_id = %context.tenant_id,
        operation,
        "Product schema write rejected: products:manage claim is missing"
    );
    Err(PortError::forbidden(
        "product.schema_write_forbidden",
        "products:manage permission is required",
    ))
}

fn schema_write_scope(
    context: &PortContext,
    operation: &'static str,
) -> Result<(Uuid, Uuid), PortError> {
    context
        .require_policy(PortCallPolicy::write())
        .map_err(|error| schema_context_error(context, operation, error))?;
    require_products_manage_claim(context, operation)?;

    let tenant_id = Uuid::parse_str(context.tenant_id.as_str()).map_err(|_| {
        tracing::warn!(
            correlation_id = %context.correlation_id,
            operation,
            code = "product.schema_tenant_id_invalid",
            "product schema write tenant context is invalid"
        );
        PortError::validation(
            "product.schema_tenant_id_invalid",
            "product request context is invalid",
        )
    })?;
    let actor_id = Uuid::parse_str(context.actor.id.as_str()).map_err(|_| {
        tracing::warn!(
            correlation_id = %context.correlation_id,
            tenant_id = %context.tenant_id,
            operation,
            code = "product.schema_actor_id_invalid",
            "product schema write actor context is invalid"
        );
        PortError::validation(
            "product.schema_actor_id_invalid",
            "product request context is invalid",
        )
    })?;

    Ok((tenant_id, actor_id))
}

fn schema_context_error(
    context: &PortContext,
    operation: &'static str,
    error: PortError,
) -> PortError {
    tracing::warn!(
        internal_code = %error.code,
        retryable = error.retryable,
        correlation_id = %context.correlation_id,
        tenant_id = %context.tenant_id,
        operation,
        code = "product.schema_context_invalid",
        "product schema write call context was rejected"
    );
    error
}

fn schema_write_error(
    context: &PortContext,
    operation: &'static str,
    error: CommerceError,
) -> PortError {
    let error_kind = schema_error_kind(&error);
    tracing::error!(
        correlation_id = %context.correlation_id,
        tenant_id = %context.tenant_id,
        operation,
        error_kind,
        code = schema_error_code(&error),
        "product catalog owner schema write failed"
    );

    match error {
        CommerceError::Database(_) => PortError::unavailable(
            "product.schema_database_unavailable",
            "product schema storage is temporarily unavailable",
        ),
        CommerceError::ProductNotFound(_) => {
            PortError::not_found("product.product_not_found", "product was not found")
        }
        CommerceError::VariantNotFound(_) => {
            PortError::not_found("product.variant_not_found", "product variant was not found")
        }
        CommerceError::ImageNotFound(_) => {
            PortError::not_found("product.image_not_found", "product image was not found")
        }
        CommerceError::DuplicateHandle { .. } => PortError::conflict(
            "product.duplicate_handle",
            "product handle conflicts with an existing product",
        ),
        CommerceError::DuplicateSku(_) => PortError::conflict(
            "product.duplicate_sku",
            "product SKU conflicts with an existing variant",
        ),
        CommerceError::Validation(_) => PortError::validation(
            "product.schema_validation",
            "product schema request is invalid",
        ),
        CommerceError::NoVariants => PortError::validation(
            "product.no_variants",
            "product requires at least one variant",
        ),
        CommerceError::CannotDeleteOnlyVariant => PortError::conflict(
            "product.cannot_delete_only_variant",
            "cannot delete the only variant of a product",
        ),
        CommerceError::CannotDeletePublished => PortError::conflict(
            "product.lifecycle_conflict",
            "product operation conflicts with the current state",
        ),
        CommerceError::InventoryDeletionBlocked(blocker) => {
            crate::error::inventory_deletion_port_error(&blocker)
        }
        CommerceError::InventoryQuantityBlocked(blocker) => {
            crate::error::inventory_quantity_port_error(&blocker)
        }
        CommerceError::Core(error) => crate::error::core_port_error(&error),
        CommerceError::VariantAxisPolicyConflict(conflict) => {
            PortError::conflict("product.variant_axis_policy_conflict", conflict.to_string())
        }
        CommerceError::Conflict(_) => PortError::conflict(
            "product.conflict",
            "product request conflicts with the current state",
        ),
    }
}

fn schema_error_kind(error: &CommerceError) -> &'static str {
    match error {
        CommerceError::Database(_) => "database",
        CommerceError::ProductNotFound(_) => "not_found",
        CommerceError::VariantNotFound(_) => "variant_not_found",
        CommerceError::ImageNotFound(_) => "image_not_found",
        CommerceError::DuplicateHandle { .. } => "duplicate_handle",
        CommerceError::DuplicateSku(_) => "duplicate_sku",
        CommerceError::Validation(_) => "validation",
        CommerceError::NoVariants => "no_variants",
        CommerceError::CannotDeleteOnlyVariant => "cannot_delete_only_variant",
        CommerceError::CannotDeletePublished => "lifecycle_conflict",
        CommerceError::InventoryDeletionBlocked(_) => "inventory_deletion_blocked",
        CommerceError::InventoryQuantityBlocked(_) => "inventory_quantity_blocked",
        CommerceError::Core(_) => "core",
        CommerceError::VariantAxisPolicyConflict(_) => "variant_axis_policy_conflict",
        CommerceError::Conflict(_) => "conflict",
    }
}

fn schema_error_code(error: &CommerceError) -> &'static str {
    match error {
        CommerceError::Database(_) => "product.schema_database_unavailable",
        CommerceError::ProductNotFound(_) => "product.product_not_found",
        CommerceError::VariantNotFound(_) => "product.variant_not_found",
        CommerceError::ImageNotFound(_) => "product.image_not_found",
        CommerceError::DuplicateHandle { .. } => "product.duplicate_handle",
        CommerceError::DuplicateSku(_) => "product.duplicate_sku",
        CommerceError::Validation(_) => "product.schema_validation",
        CommerceError::NoVariants => "product.no_variants",
        CommerceError::CannotDeleteOnlyVariant => "product.cannot_delete_only_variant",
        CommerceError::CannotDeletePublished => "product.lifecycle_conflict",
        CommerceError::InventoryDeletionBlocked(blocker) => {
            crate::error::inventory_deletion_error_code(blocker)
        }
        CommerceError::InventoryQuantityBlocked(blocker) => {
            crate::error::inventory_quantity_error_code(blocker)
        }
        CommerceError::Core(error) => crate::error::core_error_code(error),
        CommerceError::VariantAxisPolicyConflict(_) => "product.variant_axis_policy_conflict",
        CommerceError::Conflict(_) => "product.conflict",
    }
}

#[cfg(test)]
mod tests {
    use super::scoped_caller_idempotency_key;
    use uuid::Uuid;

    #[test]
    fn deployed_product_receipt_key_formula_stays_stable() {
        let key = scoped_caller_idempotency_key(
            Uuid::from_u128(0x11111111111111111111111111111111),
            Uuid::from_u128(0x22222222222222222222222222222222),
            "create_attribute",
            Some(Uuid::from_u128(0x33333333333333333333333333333333)),
            " retry-123 ",
        );

        assert_eq!(
            key,
            "commerce-graphql-product:create_attribute:2944f9218adc8b670e2dab5a8cfd2d0f5427aaa576a158be49be5143b9cc5e5c"
        );
    }
}

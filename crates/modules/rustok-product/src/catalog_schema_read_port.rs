use std::collections::HashMap;

use async_trait::async_trait;
use rustok_api::{PortCallPolicy, PortContext, PortError, PortErrorKind};
use uuid::Uuid;

use crate::ports::{product_owner_error_facts, product_port_context_facts};

use crate::services::{
    AttributeLifecycleRequest, AttributeLifecycleWorkspace, AttributeValueType,
    CatalogCategoryListRecord, CatalogCategoryMoveSnapshot, CatalogCategoryPlacementRecord,
    EffectiveAttributeSource, ProductAttributeListRecord, ProductAttributeOptionListRecord,
    ProductAttributeSchemaListRecord, ProductAttributeValueRecord, ProductCatalogSchemaService,
    ProductResolvedAttributeFilter,
};

const LIST_ATTRIBUTES_OPERATION: &str = "list_catalog_attributes";
const LIST_CATEGORIES_OPERATION: &str = "list_catalog_categories";
const LIST_SCHEMAS_OPERATION: &str = "list_attribute_schemas";
const READ_EFFECTIVE_FORM_OPERATION: &str = "read_effective_product_form";
const READ_PRODUCT_ATTRIBUTE_VALUES_OPERATION: &str = "read_product_attribute_values";
const READ_VARIANT_ATTRIBUTE_VALUES_OPERATION: &str = "read_variant_attribute_values";
const RESOLVE_STOREFRONT_ATTRIBUTE_FILTERS_OPERATION: &str = "resolve_storefront_attribute_filters";

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProductEffectiveFormSubject {
    Product { product_id: Uuid },
    Category { category_id: Uuid },
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ProductEffectiveFormRequest {
    pub subject: ProductEffectiveFormSubject,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ProductEffectiveFormProjection {
    pub category_id: Uuid,
    pub attributes: Vec<ProductEffectiveFormAttributeProjection>,
    pub detached_attribute_ids: Vec<Uuid>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ProductEffectiveFormAttributeProjection {
    pub attribute_id: Uuid,
    pub code: String,
    pub label: String,
    pub value_type: AttributeValueType,
    pub scope: String,
    pub is_localized: bool,
    pub options: Vec<ProductAttributeOptionListRecord>,
    pub group_code: Option<String>,
    pub group_label: Option<String>,
    pub is_required: bool,
    pub is_disabled: bool,
    pub position: i32,
    pub source: EffectiveAttributeSource,
    pub variant_axis_policy: String,
    pub default_variant_axis: bool,
    /// Effective validation rule object: the attribute-level `validation` merged with every
    /// schema/category `validation_overrides` that applies to this binding.
    #[serde(default)]
    pub validation: serde_json::Value,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ProductAttributeValuesRequest {
    pub product_id: Uuid,
}

pub use rustok_product_ports::ProductStorefrontAttributeFilterResolutionRequest;

/// Optional Product-owned read boundary for catalog schema directory, effective-form,
/// Product/Variant attribute-value projections, and Storefront attribute-filter resolution.
#[async_trait]
pub trait ProductCatalogSchemaReadPort: Send + Sync {
    /// Bounded administration projection, including retained archived definitions on request.
    async fn read_attribute_lifecycle(
        &self,
        context: PortContext,
        request: AttributeLifecycleRequest,
    ) -> Result<AttributeLifecycleWorkspace, PortError>;

    async fn list_attributes(
        &self,
        context: PortContext,
    ) -> Result<Vec<ProductAttributeListRecord>, PortError>;

    async fn list_categories(
        &self,
        context: PortContext,
    ) -> Result<Vec<CatalogCategoryListRecord>, PortError>;

    /// Advisory owner-local category deletion dependency snapshot.
    async fn read_category_delete_preflight(
        &self,
        _context: PortContext,
        _category_id: Uuid,
    ) -> Result<crate::services::CatalogCategoryDeletePreflight, PortError> {
        Err(PortError::unavailable(
            "product.category_delete_preflight_unavailable",
            "product category deletion preflight is unavailable",
        ))
    }

    /// Exact Product SEO locale and revision, with no fallback.
    async fn read_category_seo(
        &self,
        _context: PortContext,
        _category_id: Uuid,
    ) -> Result<crate::services::CatalogCategorySeoSnapshot, PortError> {
        Err(PortError::unavailable(
            "product.category_seo_unavailable",
            "product category SEO is unavailable",
        ))
    }

    /// Optional exact localized category copy and owner revision for editing.
    async fn read_category_copy(
        &self,
        _context: PortContext,
        _category_id: Uuid,
    ) -> Result<crate::ports::ProductTaxonomyCategoryCopySnapshot, PortError> {
        Err(PortError::unavailable(
            "product.category_copy_unavailable",
            "product category copy is unavailable",
        ))
    }

    /// Optional exact placement read for the category move compare contract.
    async fn read_category_placement(
        &self,
        _context: PortContext,
        _category_id: Uuid,
    ) -> Result<CatalogCategoryPlacementRecord, PortError> {
        Err(PortError::unavailable(
            "product.category_placement_unavailable",
            "product category placement is unavailable",
        ))
    }

    async fn read_category_move_snapshot(
        &self,
        _context: PortContext,
        _category_id: Uuid,
        _destination_parent_id: Option<Option<Uuid>>,
    ) -> Result<CatalogCategoryMoveSnapshot, PortError> {
        Err(PortError::unavailable(
            "product.category_move_snapshot_unavailable",
            "product category move snapshot is unavailable",
        ))
    }

    async fn list_schemas(
        &self,
        context: PortContext,
    ) -> Result<Vec<ProductAttributeSchemaListRecord>, PortError>;

    /// Optional effective-form projection. Existing schema-directory adapters remain
    /// source-compatible until they explicitly support this aggregate projection.
    async fn read_effective_form(
        &self,
        _context: PortContext,
        _request: ProductEffectiveFormRequest,
    ) -> Result<Option<ProductEffectiveFormProjection>, PortError> {
        Err(PortError::unavailable(
            "product.effective_form_unavailable",
            "product effective form is unavailable",
        ))
    }

    /// Optional product attribute-value projection. Existing schema-directory adapters
    /// remain source-compatible until they explicitly support this owner read.
    async fn read_product_attribute_values(
        &self,
        _context: PortContext,
        _request: ProductAttributeValuesRequest,
    ) -> Result<Vec<ProductAttributeValueRecord>, PortError> {
        Err(PortError::unavailable(
            "product.attribute_values_unavailable",
            "product attribute values are unavailable",
        ))
    }

    /// Optional Variant attribute-value projection. Existing schema-directory adapters
    /// remain source-compatible until they explicitly support this owner read.
    async fn read_variant_attribute_values(
        &self,
        _context: PortContext,
        _variant_id: Uuid,
    ) -> Result<Vec<ProductAttributeValueRecord>, PortError> {
        Err(PortError::unavailable(
            "product.variant_attribute_values_unavailable",
            "product variant attribute values are unavailable",
        ))
    }

    /// Resolves the current structural subtree; an empty result matches no products.
    async fn resolve_storefront_category_subtree(
        &self,
        _context: PortContext,
        _category_id: Uuid,
    ) -> Result<Vec<Uuid>, PortError> {
        Err(PortError::unavailable(
            "product.storefront_category_subtree_unavailable",
            "product storefront category resolution is unavailable",
        ))
    }

    /// Optional Product-owned Storefront filter resolver. Consumers receive canonical Product term
    /// expressions and never resolve attribute/option storage identities themselves.
    async fn resolve_storefront_attribute_filters(
        &self,
        _context: PortContext,
        _request: ProductStorefrontAttributeFilterResolutionRequest,
    ) -> Result<Vec<ProductResolvedAttributeFilter>, PortError> {
        Err(PortError::unavailable(
            "product.storefront_attribute_filter_resolution_unavailable",
            "product storefront attribute filter resolution is unavailable",
        ))
    }
}

#[async_trait]
impl ProductCatalogSchemaReadPort for ProductCatalogSchemaService {
    async fn read_attribute_lifecycle(
        &self,
        context: PortContext,
        request: AttributeLifecycleRequest,
    ) -> Result<AttributeLifecycleWorkspace, PortError> {
        let operation = "read_attribute_lifecycle";
        require_schema_read_context(&context, operation)?;
        if !context
            .claims
            .iter()
            .any(|claim| claim == "products:read" || claim == "products:manage")
        {
            return Err(PortError::forbidden(
                "product.schema_read_forbidden",
                "products:read permission is required",
            ));
        }
        let tenant_id = parse_tenant_id(&context, operation)?;
        ProductCatalogSchemaService::read_attribute_lifecycle(
            self,
            tenant_id,
            &context.locale,
            request,
        )
        .await
        .map_err(|error| schema_error_to_port_error(&context, operation, error))
    }

    async fn list_attributes(
        &self,
        context: PortContext,
    ) -> Result<Vec<ProductAttributeListRecord>, PortError> {
        let owner_operation = LIST_ATTRIBUTES_OPERATION;
        require_schema_read_context(&context, owner_operation)?;
        let tenant_id = parse_tenant_id(&context, owner_operation)?;
        ProductCatalogSchemaService::list_attributes(self, tenant_id, context.locale.as_str())
            .await
            .map_err(|error| schema_error_to_port_error(&context, owner_operation, error))
    }

    async fn list_categories(
        &self,
        context: PortContext,
    ) -> Result<Vec<CatalogCategoryListRecord>, PortError> {
        let owner_operation = LIST_CATEGORIES_OPERATION;
        require_schema_read_context(&context, owner_operation)?;
        let tenant_id = parse_tenant_id(&context, owner_operation)?;
        ProductCatalogSchemaService::list_categories(self, tenant_id, context.locale.as_str())
            .await
            .map_err(|error| schema_error_to_port_error(&context, owner_operation, error))
    }

    async fn read_category_delete_preflight(
        &self,
        context: PortContext,
        category_id: Uuid,
    ) -> Result<crate::services::CatalogCategoryDeletePreflight, PortError> {
        let operation = "read_category_delete_preflight";
        require_schema_read_context(&context, operation)?;
        if !context
            .claims
            .iter()
            .any(|claim| claim == "products:manage")
        {
            return Err(PortError::forbidden(
                "product.schema_read_forbidden",
                "products:manage permission is required",
            ));
        }
        let tenant_id = parse_tenant_id(&context, operation)?;
        ProductCatalogSchemaService::category_delete_preflight(self, tenant_id, category_id)
            .await
            .map_err(|error| schema_error_to_port_error(&context, operation, error))
    }

    async fn read_category_seo(
        &self,
        context: PortContext,
        category_id: Uuid,
    ) -> Result<crate::services::CatalogCategorySeoSnapshot, PortError> {
        let operation = "read_category_seo";
        require_schema_read_context(&context, operation)?;
        if !context
            .claims
            .iter()
            .any(|claim| claim == "products:read" || claim == "products:manage")
        {
            return Err(PortError::forbidden(
                "product.schema_read_forbidden",
                "products:read permission is required",
            ));
        }
        let tenant_id = parse_tenant_id(&context, operation)?;
        ProductCatalogSchemaService::category_seo(self, tenant_id, category_id, &context.locale)
            .await
            .map_err(|error| schema_error_to_port_error(&context, operation, error))
    }

    async fn read_category_copy(
        &self,
        context: PortContext,
        category_id: Uuid,
    ) -> Result<crate::ports::ProductTaxonomyCategoryCopySnapshot, PortError> {
        let operation = "read_category_copy";
        require_schema_read_context(&context, operation)?;
        if !context
            .claims
            .iter()
            .any(|claim| claim == "products:read" || claim == "products:manage")
        {
            return Err(PortError::forbidden(
                "product.schema_read_forbidden",
                "products:read permission is required",
            ));
        }
        let tenant_id = parse_tenant_id(&context, operation)?;
        ProductCatalogSchemaService::category_copy(self, tenant_id, category_id, &context.locale)
            .await
            .map_err(|error| schema_error_to_port_error(&context, operation, error))
    }

    async fn read_category_placement(
        &self,
        context: PortContext,
        category_id: Uuid,
    ) -> Result<CatalogCategoryPlacementRecord, PortError> {
        let operation = "read_category_placement";
        require_schema_read_context(&context, operation)?;
        if !context
            .claims
            .iter()
            .any(|claim| claim == "products:read" || claim == "products:manage")
        {
            return Err(PortError::forbidden(
                "product.schema_read_forbidden",
                "products:read permission is required",
            ));
        }
        let tenant_id = parse_tenant_id(&context, operation)?;
        if category_id.is_nil() {
            return Err(PortError::validation(
                "product.schema_validation",
                "product category identity is invalid",
            ));
        }
        ProductCatalogSchemaService::category_placement(self, tenant_id, category_id)
            .await
            .map_err(|error| schema_error_to_port_error(&context, operation, error))
    }

    async fn read_category_move_snapshot(
        &self,
        context: PortContext,
        category_id: Uuid,
        destination_parent_id: Option<Option<Uuid>>,
    ) -> Result<CatalogCategoryMoveSnapshot, PortError> {
        let operation = "read_category_move_snapshot";
        require_schema_read_context(&context, operation)?;
        if !context
            .claims
            .iter()
            .any(|claim| claim == "products:read" || claim == "products:manage")
        {
            return Err(PortError::forbidden(
                "product.schema_read_forbidden",
                "products:read permission is required",
            ));
        }
        let tenant_id = parse_tenant_id(&context, operation)?;
        if category_id.is_nil() {
            return Err(PortError::validation(
                "product.schema_validation",
                "product category identity is invalid",
            ));
        }
        ProductCatalogSchemaService::category_move_snapshot(
            self,
            tenant_id,
            category_id,
            destination_parent_id,
        )
        .await
        .map_err(|error| schema_error_to_port_error(&context, operation, error))
    }

    async fn list_schemas(
        &self,
        context: PortContext,
    ) -> Result<Vec<ProductAttributeSchemaListRecord>, PortError> {
        let owner_operation = LIST_SCHEMAS_OPERATION;
        require_schema_read_context(&context, owner_operation)?;
        let tenant_id = parse_tenant_id(&context, owner_operation)?;
        ProductCatalogSchemaService::list_schemas(self, tenant_id, context.locale.as_str())
            .await
            .map_err(|error| schema_error_to_port_error(&context, owner_operation, error))
    }

    async fn read_effective_form(
        &self,
        context: PortContext,
        request: ProductEffectiveFormRequest,
    ) -> Result<Option<ProductEffectiveFormProjection>, PortError> {
        let owner_operation = READ_EFFECTIVE_FORM_OPERATION;
        require_schema_read_context(&context, owner_operation)?;
        let tenant_id = parse_tenant_id(&context, owner_operation)?;
        let form = match request.subject {
            ProductEffectiveFormSubject::Product { product_id } => {
                ProductCatalogSchemaService::load_effective_form_for_product(
                    self, tenant_id, product_id,
                )
                .await
                .map_err(|error| schema_error_to_port_error(&context, owner_operation, error))?
            }
            ProductEffectiveFormSubject::Category { category_id } => Some(
                ProductCatalogSchemaService::load_effective_form_for_category(
                    self,
                    tenant_id,
                    category_id,
                    &[],
                )
                .await
                .map_err(|error| schema_error_to_port_error(&context, owner_operation, error))?,
            ),
        };
        let Some(form) = form else {
            return Ok(None);
        };

        let group_labels = ProductCatalogSchemaService::load_effective_form_group_labels(
            self,
            tenant_id,
            form.category_id,
            context.locale.as_str(),
        )
        .await
        .map_err(|error| schema_error_to_port_error(&context, owner_operation, error))?;
        let definitions =
            ProductCatalogSchemaService::list_attributes(self, tenant_id, context.locale.as_str())
                .await
                .map_err(|error| schema_error_to_port_error(&context, owner_operation, error))?
                .into_iter()
                .map(|attribute| (attribute.id, attribute))
                .collect::<HashMap<_, _>>();
        let effective_attribute_ids = form
            .attributes
            .iter()
            .map(|binding| binding.attribute_id)
            .collect::<Vec<_>>();
        let mut options_by_attribute = ProductCatalogSchemaService::list_attribute_options(
            self,
            tenant_id,
            &effective_attribute_ids,
            context.locale.as_str(),
        )
        .await
        .map_err(|error| schema_error_to_port_error(&context, owner_operation, error))?
        .into_iter()
        .fold(
            HashMap::<Uuid, Vec<ProductAttributeOptionListRecord>>::new(),
            |mut map, option| {
                map.entry(option.attribute_id).or_default().push(option);
                map
            },
        );

        let mut attributes = Vec::with_capacity(form.attributes.len());
        for binding in form.attributes {
            let Some(definition) = definitions.get(&binding.attribute_id) else {
                let context_facts = product_port_context_facts(&context);
                tracing::error!(
                    attribute_id_non_nil = !binding.attribute_id.is_nil(),
                    correlation_id_length = context_facts.correlation_id_length,
                    tenant_id_length = context_facts.tenant_id_length,
                    operation = owner_operation,
                    code = "product.attribute_definition_missing",
                    "effective Product form references a missing attribute definition"
                );
                return Err(PortError::invariant_violation(
                    "product.attribute_definition_missing",
                    "product operation could not be completed safely",
                ));
            };
            let group_label = binding
                .group_code
                .as_ref()
                .and_then(|code| group_labels.get(code).cloned());
            attributes.push(ProductEffectiveFormAttributeProjection {
                attribute_id: binding.attribute_id,
                code: definition.code.clone(),
                label: definition.label.clone(),
                value_type: definition.value_type,
                scope: definition.scope.clone(),
                is_localized: definition.is_localized,
                options: options_by_attribute
                    .remove(&binding.attribute_id)
                    .unwrap_or_default(),
                group_code: binding.group_code,
                group_label,
                is_required: binding.is_required,
                is_disabled: binding.is_disabled,
                position: binding.position,
                source: binding.source,
                variant_axis_policy: binding.variant_axis_policy,
                default_variant_axis: binding.default_variant_axis,
                validation: binding.validation,
            });
        }

        Ok(Some(ProductEffectiveFormProjection {
            category_id: form.category_id,
            attributes,
            detached_attribute_ids: form.detached_attribute_ids,
        }))
    }

    async fn read_product_attribute_values(
        &self,
        context: PortContext,
        request: ProductAttributeValuesRequest,
    ) -> Result<Vec<ProductAttributeValueRecord>, PortError> {
        let owner_operation = READ_PRODUCT_ATTRIBUTE_VALUES_OPERATION;
        require_schema_read_context(&context, owner_operation)?;
        let tenant_id = parse_tenant_id(&context, owner_operation)?;
        ProductCatalogSchemaService::load_product_attribute_values(
            self,
            tenant_id,
            request.product_id,
            context.locale.as_str(),
        )
        .await
        .map_err(|error| schema_error_to_port_error(&context, owner_operation, error))
    }

    async fn read_variant_attribute_values(
        &self,
        context: PortContext,
        variant_id: Uuid,
    ) -> Result<Vec<ProductAttributeValueRecord>, PortError> {
        let owner_operation = READ_VARIANT_ATTRIBUTE_VALUES_OPERATION;
        require_schema_read_context(&context, owner_operation)?;
        let tenant_id = parse_tenant_id(&context, owner_operation)?;
        ProductCatalogSchemaService::load_variant_attribute_values(
            self,
            tenant_id,
            variant_id,
            context.locale.as_str(),
        )
        .await
        .map_err(|error| schema_error_to_port_error(&context, owner_operation, error))
    }

    async fn resolve_storefront_category_subtree(
        &self,
        context: PortContext,
        category_id: Uuid,
    ) -> Result<Vec<Uuid>, PortError> {
        let operation = "resolve_storefront_category_subtree";
        require_schema_read_context(&context, operation)?;
        let tenant_id = parse_tenant_id(&context, operation)?;
        self.storefront_category_subtree(tenant_id, category_id)
            .await
            .map_err(|error| schema_error_to_port_error(&context, operation, error))
    }

    async fn resolve_storefront_attribute_filters(
        &self,
        context: PortContext,
        request: ProductStorefrontAttributeFilterResolutionRequest,
    ) -> Result<Vec<ProductResolvedAttributeFilter>, PortError> {
        let owner_operation = RESOLVE_STOREFRONT_ATTRIBUTE_FILTERS_OPERATION;
        require_schema_read_context(&context, owner_operation)?;
        let tenant_id = parse_tenant_id(&context, owner_operation)?;
        self.resolve_storefront_attribute_filter_terms_before(
            tenant_id,
            context.locale.as_str(),
            request.fallback_locale.as_str(),
            request.filters.as_slice(),
            context.deadline_ms,
        )
        .await
        .map_err(|error| {
            if let crate::CommerceError::Database(db_error) = &error
                && crate::services::catalog::helpers::is_catalog_read_sql_timeout(db_error)
            {
                return PortError::timeout(
                    "product.storefront_attribute_filters_sql_deadline",
                    "Product Storefront attribute filter SQL deadline elapsed",
                );
            }
            schema_error_to_port_error(&context, owner_operation, error)
        })
    }
}

#[async_trait]
impl rustok_product_ports::ProductStorefrontAttributeFilterReadPort
    for ProductCatalogSchemaService
{
    async fn resolve_storefront_attribute_filters(
        &self,
        context: PortContext,
        request: ProductStorefrontAttributeFilterResolutionRequest,
    ) -> Result<Vec<ProductResolvedAttributeFilter>, PortError> {
        ProductCatalogSchemaReadPort::resolve_storefront_attribute_filters(self, context, request)
            .await
    }
}

fn require_schema_read_context(
    context: &PortContext,
    owner_operation: &'static str,
) -> Result<(), PortError> {
    context
        .require_policy(PortCallPolicy::read())
        .map_err(|error| {
            let context_facts = product_port_context_facts(context);
            tracing::warn!(
                owner_code_length = error.code.chars().count(),
                owner_message_length = error.message.chars().count(),
                kind = ?error.kind,
                retryable = error.retryable,
                correlation_id_length = context_facts.correlation_id_length,
                tenant_id_length = context_facts.tenant_id_length,
                operation = owner_operation,
                code = "product.schema_context_invalid",
                "Product catalog schema read context was rejected"
            );
            let PortError {
                kind,
                code,
                retryable,
                ..
            } = error;
            match kind {
                PortErrorKind::Timeout => {
                    PortError::timeout(code, "product schema request context is invalid")
                }
                PortErrorKind::Validation => {
                    PortError::validation(code, "product schema request context is invalid")
                }
                kind => PortError::new(
                    kind,
                    "product.schema_context_invalid",
                    "product schema request context is invalid",
                    retryable,
                ),
            }
        })
}

fn parse_tenant_id(
    context: &PortContext,
    owner_operation: &'static str,
) -> Result<Uuid, PortError> {
    Uuid::parse_str(&context.tenant_id)
        .ok()
        .filter(|tenant_id| !tenant_id.is_nil())
        .ok_or_else(|| {
            let context_facts = product_port_context_facts(context);
            tracing::warn!(
                correlation_id_length = context_facts.correlation_id_length,
                tenant_id_length = context_facts.tenant_id_length,
                operation = owner_operation,
                code = "product.tenant_id_invalid",
                "Product catalog schema tenant context is invalid"
            );
            PortError::validation(
                "product.tenant_id_invalid",
                "product schema request context is invalid",
            )
        })
}

fn schema_error_to_port_error(
    context: &PortContext,
    owner_operation: &'static str,
    error: crate::CommerceError,
) -> PortError {
    use crate::CommerceError;

    let error_facts = product_owner_error_facts(&error);
    let code = match &error {
        CommerceError::Database(_) => "product.database_unavailable",
        CommerceError::Validation(_) => "product.validation",
        CommerceError::ProductNotFound(_) => "product.product_not_found",
        CommerceError::VariantNotFound(_) => "product.variant_not_found",
        CommerceError::Core(error) => crate::error::core_error_code(error),
        CommerceError::Conflict(_) | CommerceError::VariantAxisPolicyConflict(_) => {
            "product.conflict"
        }
        _ => "product.invariant_violation",
    };
    let context_facts = product_port_context_facts(context);
    tracing::error!(
        error_variant = error_facts.error_variant,
        text_field_count = error_facts.text_field_count,
        text_total_length = error_facts.text_total_length,
        uuid_field_count = error_facts.uuid_field_count,
        uuid_non_nil_count = error_facts.uuid_non_nil_count,
        opaque_payload_present = error_facts.opaque_payload_present,
        correlation_id_length = context_facts.correlation_id_length,
        tenant_id_length = context_facts.tenant_id_length,
        operation = owner_operation,
        code,
        "Product catalog schema owner read failed"
    );

    match error {
        CommerceError::Database(_) => PortError::unavailable(
            "product.database_unavailable",
            "product storage is temporarily unavailable",
        ),
        CommerceError::Validation(_) => {
            PortError::validation("product.validation", "product request is invalid")
        }
        CommerceError::ProductNotFound(_) => {
            PortError::not_found("product.product_not_found", "product was not found")
        }
        CommerceError::VariantNotFound(_) => {
            PortError::not_found("product.variant_not_found", "product variant was not found")
        }
        CommerceError::InventoryDeletionBlocked(blocker) => {
            crate::error::inventory_deletion_port_error(&blocker)
        }
        CommerceError::InventoryQuantityBlocked(blocker) => {
            crate::error::inventory_quantity_port_error(&blocker)
        }
        CommerceError::Core(error) => crate::error::core_port_error(&error),
        CommerceError::Conflict(_) | CommerceError::VariantAxisPolicyConflict(_) => {
            PortError::conflict(
                "product.conflict",
                "product request conflicts with the current state",
            )
        }
        _ => PortError::invariant_violation(
            "product.invariant_violation",
            "product operation could not be completed safely",
        ),
    }
}

#[cfg(test)]
mod dependency_policy_tests {
    use super::*;
    #[test]
    fn schema_context_rejection_keeps_deadline_and_tenant_policy_without_payload() {
        let context = PortContext::new(
            "private-invalid-tenant",
            rustok_api::PortActor::system(),
            "private-locale",
            "private-correlation",
        );
        let deadline = require_schema_read_context(&context, "scenario").unwrap_err();
        assert_eq!(deadline.kind, PortErrorKind::Timeout);
        assert!(deadline.retryable);
        assert!(!deadline.message.contains("private-"));
        let context = context.with_deadline(std::time::Duration::from_secs(1));
        assert!(require_schema_read_context(&context, "scenario").is_ok());
        let tenant = parse_tenant_id(&context, "scenario").unwrap_err();
        assert_eq!(tenant.kind, PortErrorKind::Validation);
        assert_eq!(tenant.code, "product.tenant_id_invalid");
        assert!(!tenant.retryable);
        assert!(!tenant.message.contains("private-"));

        let nil_context = PortContext::new(
            Uuid::nil().to_string(),
            rustok_api::PortActor::system(),
            "en",
            "corr-nil",
        )
        .with_deadline(std::time::Duration::from_secs(1));
        let nil_tenant = parse_tenant_id(&nil_context, "scenario")
            .expect_err("nil tenant UUID must be rejected");
        assert_eq!(nil_tenant.kind, PortErrorKind::Validation);
        assert_eq!(nil_tenant.code, "product.tenant_id_invalid");
    }

    #[test]
    fn schema_reads_do_not_mask_nested_permission_or_storage_failures() {
        use rustok_core::error::Error as CoreError;
        let context = PortContext::new(
            "tenant",
            rustok_api::PortActor::service("test"),
            "en",
            "corr",
        );
        for (error, expected) in [
            (
                CoreError::Forbidden("private-marker".into()),
                PortErrorKind::Forbidden,
            ),
            (
                CoreError::External("private-marker".into()),
                PortErrorKind::Unavailable,
            ),
            (
                CoreError::Internal("private-marker".into()),
                PortErrorKind::InvariantViolation,
            ),
        ] {
            let port =
                schema_error_to_port_error(&context, "test", crate::CommerceError::Core(error));
            assert_eq!(port.kind, expected);
            assert!(!port.message.contains("private-marker"));
        }
    }
}

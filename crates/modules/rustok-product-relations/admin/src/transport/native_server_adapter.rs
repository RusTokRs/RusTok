use leptos::prelude::*;
use std::fmt::{Display, Formatter};

use crate::model::{
    ProductRelationItem, ProductRelationsAdminCommand, ProductRelationsAdminCommandResult,
    ProductRelationsAdminFilters,
};

#[derive(Debug, Clone)]
pub struct NativeProductRelationsAdminError(pub String);

impl Display for NativeProductRelationsAdminError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.0.as_str())
    }
}

impl std::error::Error for NativeProductRelationsAdminError {}

impl From<ServerFnError> for NativeProductRelationsAdminError {
    fn from(value: ServerFnError) -> Self {
        Self(value.to_string())
    }
}

pub async fn load_relations(
    filters: ProductRelationsAdminFilters,
) -> Result<Vec<ProductRelationItem>, NativeProductRelationsAdminError> {
    product_relations_list_native(filters)
        .await
        .map_err(Into::into)
}

pub async fn execute_command(
    idempotency_key: String,
    command: ProductRelationsAdminCommand,
) -> Result<ProductRelationsAdminCommandResult, NativeProductRelationsAdminError> {
    product_relations_command_native(idempotency_key, command)
        .await
        .map_err(Into::into)
}

#[server(prefix = "/api/fn", endpoint = "product_relations/list")]
async fn product_relations_list_native(
    filters: ProductRelationsAdminFilters,
) -> Result<Vec<ProductRelationItem>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::{AuthContext, HostRuntimeContext, Permission, TenantContext};
        use rustok_product_relations::{
            ProductRelationService, ProductRelationsPort, dto::RelationType,
        };
        use std::str::FromStr;

        let runtime = expect_context::<HostRuntimeContext>();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        ensure_tenant(&auth, &tenant, Permission::PRODUCTS_READ)?;

        let product_id_str = filters
            .product_id
            .ok_or_else(|| ServerFnError::new("product_id is required"))?;
        let product_id = parse_uuid(&product_id_str, "product_id")?;

        let rtype = filters
            .relation_type
            .as_deref()
            .map(RelationType::from_str)
            .transpose()
            .map_err(|error| ServerFnError::new(relation_error_copy(&error.into())))?;

        let service = ProductRelationService::new(runtime.db_clone());
        let list = service
            .list_relations(tenant.id, product_id, rtype)
            .await
            .map_err(|error| ServerFnError::new(relation_error_copy(&error)))?;

        Ok(list
            .into_iter()
            .map(|dto| ProductRelationItem {
                id: dto.id.to_string(),
                product_id: dto.product_id.to_string(),
                related_product_id: dto.related_product_id.to_string(),
                relation_type: dto.relation_type.as_str().to_string(),
                position: dto.position,
                metadata: dto.metadata,
                created_at: dto.created_at.to_rfc3339(),
                updated_at: dto.updated_at.to_rfc3339(),
            })
            .collect())
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = filters;
        Err(ServerFnError::new(
            "product_relations list requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "product_relations/command")]
async fn product_relations_command_native(
    idempotency_key: String,
    command: ProductRelationsAdminCommand,
) -> Result<ProductRelationsAdminCommandResult, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::{AuthContext, HostRuntimeContext, Permission, TenantContext};
        use rustok_product_relations::{
            ProductRelationCommandContext, ProductRelationService,
            dto::{CreateProductRelationInput, RelationType, ReorderProductRelationsInput},
        };
        use std::str::FromStr;

        let runtime = expect_context::<HostRuntimeContext>();
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;

        ensure_tenant(&auth, &tenant, Permission::PRODUCTS_UPDATE)?;

        let service = ProductRelationService::new(runtime.db_clone()).with_product_reference_port(
            runtime
                .shared_get::<Option<
                    std::sync::Arc<rustok_product_relations::NativeProductStructuralReferencePort>,
                >>()
                .flatten(),
        );

        match command {
            ProductRelationsAdminCommand::Add { draft } => {
                let p_id = parse_uuid(&draft.product_id, "product_id")?;
                let rel_p_id = parse_uuid(&draft.related_product_id, "related_product_id")?;
                let rtype = RelationType::from_str(&draft.relation_type)
                    .map_err(|error| ServerFnError::new(relation_error_copy(&error.into())))?;
                let receipt_key = scoped_relation_command_key(
                    tenant.id,
                    auth.user_id,
                    "add_product_relation",
                    None,
                    &idempotency_key,
                )?;

                let created = service
                    .create_relation_idempotent(
                        ProductRelationCommandContext::new(
                            tenant.id,
                            Some(auth.user_id),
                            receipt_key.as_str(),
                        ),
                        CreateProductRelationInput {
                            product_id: p_id,
                            related_product_id: rel_p_id,
                            relation_type: rtype,
                            position: draft.position,
                            metadata: draft.metadata,
                        },
                    )
                    .await
                    .map_err(|error| ServerFnError::new(relation_command_error_copy(&error)))?;

                Ok(ProductRelationsAdminCommandResult {
                    item: Some(ProductRelationItem {
                        id: created.id.to_string(),
                        product_id: created.product_id.to_string(),
                        related_product_id: created.related_product_id.to_string(),
                        relation_type: created.relation_type.as_str().to_string(),
                        position: created.position,
                        metadata: created.metadata,
                        created_at: created.created_at.to_rfc3339(),
                        updated_at: created.updated_at.to_rfc3339(),
                    }),
                    items: vec![],
                    success: true,
                })
            }
            ProductRelationsAdminCommand::Remove { id } => {
                let rel_id = parse_uuid(&id, "relation_id")?;
                let receipt_key = scoped_relation_command_key(
                    tenant.id,
                    auth.user_id,
                    "remove_product_relation",
                    Some(rel_id),
                    &idempotency_key,
                )?;
                service
                    .delete_relation_idempotent(
                        ProductRelationCommandContext::new(
                            tenant.id,
                            Some(auth.user_id),
                            receipt_key.as_str(),
                        ),
                        rel_id,
                    )
                    .await
                    .map_err(|error| ServerFnError::new(relation_command_error_copy(&error)))?;

                Ok(ProductRelationsAdminCommandResult {
                    item: None,
                    items: vec![],
                    success: true,
                })
            }
            ProductRelationsAdminCommand::Reorder {
                product_id,
                relation_type,
                ordered_ids,
            } => {
                let p_id = parse_uuid(&product_id, "product_id")?;
                let rtype = RelationType::from_str(&relation_type)
                    .map_err(|error| ServerFnError::new(relation_error_copy(&error.into())))?;
                let o_ids = ordered_ids
                    .into_iter()
                    .map(|id| parse_uuid(&id, "ordered_id"))
                    .collect::<Result<Vec<_>, _>>()?;
                let receipt_key = scoped_relation_command_key(
                    tenant.id,
                    auth.user_id,
                    "reorder_product_relations",
                    Some(p_id),
                    &idempotency_key,
                )?;

                let reordered = service
                    .reorder_relations_idempotent(
                        ProductRelationCommandContext::new(
                            tenant.id,
                            Some(auth.user_id),
                            receipt_key.as_str(),
                        ),
                        ReorderProductRelationsInput {
                            product_id: p_id,
                            relation_type: rtype,
                            ordered_relation_ids: o_ids,
                        },
                    )
                    .await
                    .map_err(|error| ServerFnError::new(relation_command_error_copy(&error)))?;

                Ok(ProductRelationsAdminCommandResult {
                    item: None,
                    items: reordered
                        .into_iter()
                        .map(|dto| ProductRelationItem {
                            id: dto.id.to_string(),
                            product_id: dto.product_id.to_string(),
                            related_product_id: dto.related_product_id.to_string(),
                            relation_type: dto.relation_type.as_str().to_string(),
                            position: dto.position,
                            metadata: dto.metadata,
                            created_at: dto.created_at.to_rfc3339(),
                            updated_at: dto.updated_at.to_rfc3339(),
                        })
                        .collect(),
                    success: true,
                })
            }
        }
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (idempotency_key, command);
        Err(ServerFnError::new(
            "product_relations command requires the `ssr` feature",
        ))
    }
}

#[cfg(feature = "ssr")]
use rustok_product_relations::ProductRelationCommandError;

#[cfg(feature = "ssr")]
/// Bounded operator copy for one Product relation domain failure.
fn relation_error_copy(error: &rustok_product_relations::ProductRelationError) -> String {
    match error {
        rustok_product_relations::ProductRelationError::Database(db_err) => {
            tracing::error!(%db_err, "Product relations database operation failed");
            "Internal database error".to_owned()
        }
        rustok_product_relations::ProductRelationError::Outbox(outbox_err) => {
            tracing::error!(%outbox_err, "Product relations outbox operation failed");
            "Internal processing error".to_owned()
        }
        rustok_product_relations::ProductRelationError::InvalidRelationType(_)
        | rustok_product_relations::ProductRelationError::InvalidInput(_) => {
            "Invalid product relation request".to_owned()
        }
        other => other.to_string(),
    }
}

#[cfg(feature = "ssr")]
/// Bounded operator copy for one owner-receipt failure.
///
/// Receipt errors cross a database boundary, so their internal messages can contain driver or
/// storage detail. Native server functions are public operator transports and must never forward
/// that text verbatim.
fn relation_receipt_error_copy(error: &rustok_api::PortError) -> String {
    tracing::error!(
        internal_code = %error.code,
        retryable = error.retryable,
        %error,
        "Product relations receipt error"
    );

    match (&error.kind, error.code.as_str()) {
        (
            rustok_api::PortErrorKind::Unavailable | rustok_api::PortErrorKind::Timeout,
            "outbox.operation_receipt_in_progress",
        ) => {
            "The same product relation operation is still being processed; retry with the same idempotency key"
                .to_owned()
        }
        (rustok_api::PortErrorKind::Unavailable | rustok_api::PortErrorKind::Timeout, _) => {
            "Product relation operation is temporarily unavailable; retry with the same idempotency key"
                .to_owned()
        }
        (rustok_api::PortErrorKind::Validation, "outbox.operation_receipt_identity_invalid") => {
            "Idempotency key is invalid".to_owned()
        }
        (rustok_api::PortErrorKind::Validation, _) => "Invalid product relation request".to_owned(),
        (rustok_api::PortErrorKind::Conflict, "outbox.operation_receipt_conflict") => {
            "This idempotency key is already associated with a different product relation request"
                .to_owned()
        }
        (rustok_api::PortErrorKind::Conflict, _) => {
            "Product relation request conflicts with current state".to_owned()
        }
        (
            rustok_api::PortErrorKind::NotFound
            | rustok_api::PortErrorKind::Forbidden
            | rustok_api::PortErrorKind::InvariantViolation,
            _,
        ) => {
            "Product relation operation could not be completed safely; retry with the same idempotency key"
                .to_owned()
        }
    }
}

#[cfg(feature = "ssr")]
/// Bounded operator copy for one failed idempotent Product relation command.
fn relation_command_error_copy(error: &ProductRelationCommandError) -> String {
    match error {
        ProductRelationCommandError::Domain(error) => relation_error_copy(error),
        ProductRelationCommandError::Receipt(error) => relation_receipt_error_copy(error),
    }
}

#[cfg(feature = "ssr")]
fn ensure_tenant(
    auth: &rustok_api::AuthContext,
    tenant: &rustok_api::TenantContext,
    required_permission: rustok_api::Permission,
) -> Result<(), ServerFnError> {
    if auth.tenant_id.is_nil() || auth.user_id.is_nil() || tenant.id.is_nil() {
        return Err(ServerFnError::new("Authentication required"));
    }
    if auth.tenant_id != tenant.id {
        return Err(ServerFnError::new("Permission denied: tenant mismatch"));
    }
    if !rustok_api::has_effective_permission(&auth.permissions, &required_permission) {
        return Err(ServerFnError::new(format!(
            "Permission denied: required permission {}",
            required_permission
        )));
    }
    Ok(())
}

#[cfg(feature = "ssr")]
fn scoped_relation_command_key(
    tenant_id: uuid::Uuid,
    user_id: uuid::Uuid,
    operation: &str,
    subject_id: Option<uuid::Uuid>,
    caller_key: &str,
) -> Result<String, ServerFnError> {
    const MAX_CALLER_IDEMPOTENCY_KEY_LENGTH: usize = 191;

    let caller_key = caller_key.trim();
    if caller_key.is_empty() {
        return Err(ServerFnError::new(
            "Product relation command idempotency key must not be empty",
        ));
    }
    if caller_key.len() > MAX_CALLER_IDEMPOTENCY_KEY_LENGTH {
        return Err(ServerFnError::new(format!(
            "Product relation command idempotency key must contain at most {MAX_CALLER_IDEMPOTENCY_KEY_LENGTH} bytes"
        )));
    }

    Ok(rustok_product_relations::scoped_caller_idempotency_key(
        tenant_id, user_id, operation, subject_id, caller_key,
    ))
}

#[cfg(feature = "ssr")]
fn parse_uuid(value: &str, field: &str) -> Result<uuid::Uuid, ServerFnError> {
    uuid::Uuid::parse_str(value.trim()).map_err(|_| ServerFnError::new(format!("Invalid {field}")))
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::relation_receipt_error_copy;

    #[test]
    fn receipt_storage_errors_keep_driver_detail_out_of_native_copy() {
        let internal_message = "database driver detail for internal-db.example is unavailable";
        let error =
            rustok_api::PortError::timeout("outbox.operation_receipt_timeout", internal_message);
        assert_eq!(error.message, internal_message);
        let copy = relation_receipt_error_copy(&error);

        assert_eq!(
            copy,
            "Product relation operation is temporarily unavailable; retry with the same idempotency key"
        );
        assert!(!copy.contains("internal-db.example"));
        assert!(!copy.contains("driver detail"));
    }
}

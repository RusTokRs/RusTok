use async_graphql::{Context, Object, Result};
use rustok_api::Permission;
use rustok_core::field_schema::FieldType;
use uuid::Uuid;

use super::{
    AttachedFieldPolicyObject, AttachedValuesObject, CreateFieldDefinitionInput,
    CreateFlexEntryInput, CreateFlexSchemaInput, DeleteFieldDefinitionPayload, DeleteFlexPayload,
    FieldDefinitionObject, FlexEntryObject, FlexSchemaObject, ResetAttachedFieldPolicyInput,
    ResetStandaloneFieldPolicyInput, SetAttachedFieldPolicyInput, SetStandaloneFieldPolicyInput,
    StandaloneFieldPolicyObject, UpdateAttachedValuesInput, UpdateFieldDefinitionInput,
    UpdateFlexEntryInput, UpdateFlexSchemaInput, bad_user_input, map_attached_field_policy_error,
    map_flex_error, map_standalone_field_policy_error, require_access, require_attached_access,
    runtime::runtime,
};
use crate::{
    CreateFieldDefinitionCommand, CreateFlexEntryCommand, CreateFlexSchemaCommand,
    FlexAttachedFieldPolicy, FlexAttachedFieldPolicyResolution, FlexStandaloneFieldPolicy,
    FlexStandaloneFieldPolicyResolution, UpdateFieldDefinitionCommand, UpdateFlexEntryCommand,
    UpdateFlexSchemaCommand,
};

#[derive(Default)]
pub struct FlexMutation;

#[Object]
impl FlexMutation {
    /// Registers an attached custom field definition for an entity type within the current tenant.
    async fn create_field_definition(
        &self,
        ctx: &Context<'_>,
        input: CreateFieldDefinitionInput,
    ) -> Result<FieldDefinitionObject> {
        let (tenant, auth, entity_type) =
            require_attached_access(ctx, Permission::FLEX_SCHEMAS_CREATE, input.entity_type)
                .await?;
        let runtime = runtime(ctx)?;

        let field_type: FieldType =
            serde_json::from_value(serde_json::Value::String(input.field_type.clone()))
                .map_err(|_| bad_user_input("Unknown field_type value"))?;

        let label = serde_json::from_value(input.label)
            .map_err(|_| bad_user_input("label must be a JSON object {\"en\": \"...\"}"))?;

        let description = input
            .description
            .map(|value| {
                serde_json::from_value(value)
                    .map_err(|_| bad_user_input("description must be a JSON object"))
            })
            .transpose()?;

        let validation = input
            .validation
            .map(|value| {
                serde_json::from_value(value)
                    .map_err(|_| bad_user_input("validation must be a valid ValidationRule JSON"))
            })
            .transpose()?;

        let mut context = super::attached_values_context(
            &auth,
            tenant.default_locale,
            Some(input.idempotency_key),
        );
        context.claims = auth.permissions.iter().map(ToString::to_string).collect();
        let operation_id = flex_ports::definition_operation_id(&context)
            .map_err(super::map_flex_definition_command_error)?;
        let receipt = runtime
            .create_definition(
                context,
                flex_ports::FlexDefinitionCreateRequest {
                    tenant_id: tenant.id,
                    entity_type: entity_type.clone(),
                    actor_id: auth.user_id,
                    operation_id,
                    command: CreateFieldDefinitionCommand {
                        field_key: input.field_key,
                        field_type,
                        label,
                        description,
                        is_localized: input.is_localized,
                        is_required: input.is_required,
                        default_value: input.default_value,
                        validation,
                        position: input.position,
                    },
                },
            )
            .await
            .map_err(super::map_flex_definition_command_error)?;

        invalidate_field_def_cache(runtime, tenant.id, &entity_type).await;

        Ok(FieldDefinitionObject::from(receipt.definition))
    }

    /// Update an attached custom field definition.
    async fn update_field_definition(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        input: UpdateFieldDefinitionInput,
    ) -> Result<FieldDefinitionObject> {
        let (tenant, auth, entity_type) =
            require_attached_access(ctx, Permission::FLEX_SCHEMAS_UPDATE, input.entity_type)
                .await?;
        let runtime = runtime(ctx)?;

        let label = input
            .label
            .map(|value| {
                serde_json::from_value(value)
                    .map_err(|_| bad_user_input("label must be a JSON object"))
            })
            .transpose()?;

        let description = input
            .description
            .map(|value| {
                serde_json::from_value(value)
                    .map_err(|_| bad_user_input("description must be a JSON object"))
            })
            .transpose()?;

        let validation = input
            .validation
            .map(|value| {
                serde_json::from_value(value)
                    .map_err(|_| bad_user_input("validation must be a valid ValidationRule JSON"))
            })
            .transpose()?;

        let mut context = super::attached_values_context(
            &auth,
            tenant.default_locale,
            Some(input.idempotency_key),
        );
        context.claims = auth.permissions.iter().map(ToString::to_string).collect();
        let operation_id = flex_ports::definition_operation_id(&context)
            .map_err(super::map_flex_definition_command_error)?;
        let receipt = runtime
            .update_definition(
                context,
                flex_ports::FlexDefinitionUpdateRequest {
                    tenant_id: tenant.id,
                    entity_type: entity_type.clone(),
                    actor_id: auth.user_id,
                    operation_id,
                    definition_id: id,
                    expected_revision: input.expected_revision,
                    command: UpdateFieldDefinitionCommand {
                        label,
                        description,
                        is_localized: input.is_localized,
                        is_required: input.is_required,
                        default_value: input.default_value,
                        validation,
                        position: input.position,
                        is_active: input.is_active,
                        verify_existing_values: input.verify_existing_values.unwrap_or(false),
                    },
                },
            )
            .await
            .map_err(super::map_flex_definition_command_error)?;

        invalidate_field_def_cache(runtime, tenant.id, &entity_type).await;

        Ok(FieldDefinitionObject::from(receipt.definition))
    }

    /// Soft-delete an attached custom field definition under exact CAS.
    async fn delete_field_definition(
        &self,
        ctx: &Context<'_>,
        entity_type: Option<String>,
        id: Uuid,
        idempotency_key: String,
        expected_revision: String,
    ) -> Result<DeleteFieldDefinitionPayload> {
        let (tenant, auth, entity_type) =
            require_attached_access(ctx, Permission::FLEX_SCHEMAS_DELETE, entity_type).await?;
        let runtime = runtime(ctx)?;
        let mut context =
            super::attached_values_context(&auth, tenant.default_locale, Some(idempotency_key));
        context.claims = auth.permissions.iter().map(ToString::to_string).collect();
        let operation_id = flex_ports::definition_operation_id(&context)
            .map_err(super::map_flex_definition_command_error)?;
        runtime
            .deactivate_definition(
                context,
                flex_ports::FlexDefinitionDeactivateRequest {
                    tenant_id: tenant.id,
                    actor_id: auth.user_id,
                    entity_type: entity_type.clone(),
                    operation_id,
                    definition_id: id,
                    expected_revision,
                },
            )
            .await
            .map_err(super::map_flex_definition_command_error)?;
        invalidate_field_def_cache(runtime, tenant.id, &entity_type).await;
        Ok(DeleteFieldDefinitionPayload { success: true })
    }

    /// Reorder every attached definition exactly once, with exact revisions.
    async fn reorder_field_definitions(
        &self,
        ctx: &Context<'_>,
        entity_type: Option<String>,
        items: Vec<super::FlexDefinitionOrderInput>,
        idempotency_key: String,
    ) -> Result<Vec<FieldDefinitionObject>> {
        let (tenant, auth, entity_type) =
            require_attached_access(ctx, Permission::FLEX_SCHEMAS_UPDATE, entity_type).await?;
        let runtime = runtime(ctx)?;
        let mut context =
            super::attached_values_context(&auth, tenant.default_locale, Some(idempotency_key));
        context.claims = auth.permissions.iter().map(ToString::to_string).collect();
        let operation_id = flex_ports::definition_operation_id(&context)
            .map_err(super::map_flex_definition_command_error)?;
        let receipt = runtime
            .reorder_definitions(
                context,
                flex_ports::FlexDefinitionReorderRequest {
                    tenant_id: tenant.id,
                    actor_id: auth.user_id,
                    entity_type: entity_type.clone(),
                    operation_id,
                    items: items
                        .into_iter()
                        .map(|item| flex_ports::FlexDefinitionOrderItem {
                            definition_id: item.definition_id,
                            expected_revision: item.expected_revision,
                        })
                        .collect(),
                },
            )
            .await
            .map_err(super::map_flex_definition_command_error)?;
        invalidate_field_def_cache(runtime, tenant.id, &entity_type).await;
        Ok(receipt
            .definitions
            .into_iter()
            .map(FieldDefinitionObject::from)
            .collect())
    }

    /// Create or replace explicit classification / AI-export policy for one attached field.
    async fn set_attached_field_policy(
        &self,
        ctx: &Context<'_>,
        input: SetAttachedFieldPolicyInput,
    ) -> Result<AttachedFieldPolicyObject> {
        let (tenant, _, entity_type) =
            require_attached_access(ctx, Permission::FLEX_SCHEMAS_UPDATE, input.entity_type)
                .await?;
        let runtime = runtime(ctx)?;
        ensure_attached_policy_field_exists(runtime, tenant.id, &entity_type, &input.field_key)
            .await?;

        let policy = FlexAttachedFieldPolicy {
            classification: input.classification.into(),
            ai_export_allowed: input.ai_export_allowed,
        };
        crate::upsert_attached_field_policy(
            runtime.db(),
            tenant.id,
            &entity_type,
            &input.field_key,
            policy,
        )
        .await
        .map_err(map_attached_field_policy_error)?;

        Ok(AttachedFieldPolicyObject::from_resolution(
            entity_type,
            input.field_key,
            FlexAttachedFieldPolicyResolution {
                policy,
                explicit: true,
            },
        ))
    }

    /// Remove explicit policy for one attached field and restore the fail-closed default.
    async fn reset_attached_field_policy(
        &self,
        ctx: &Context<'_>,
        input: ResetAttachedFieldPolicyInput,
    ) -> Result<AttachedFieldPolicyObject> {
        let (tenant, _, entity_type) =
            require_attached_access(ctx, Permission::FLEX_SCHEMAS_UPDATE, input.entity_type)
                .await?;
        let runtime = runtime(ctx)?;
        ensure_attached_policy_field_exists(runtime, tenant.id, &entity_type, &input.field_key)
            .await?;

        crate::delete_attached_field_policy(
            runtime.db(),
            tenant.id,
            &entity_type,
            &input.field_key,
        )
        .await
        .map_err(map_attached_field_policy_error)?;

        Ok(AttachedFieldPolicyObject::from_resolution(
            entity_type,
            input.field_key,
            FlexAttachedFieldPolicyResolution::default(),
        ))
    }

    /// Create or replace explicit classification / AI-export policy for one standalone field.
    async fn set_standalone_field_policy(
        &self,
        ctx: &Context<'_>,
        input: SetStandaloneFieldPolicyInput,
    ) -> Result<StandaloneFieldPolicyObject> {
        let (tenant, _) = require_access(ctx, Permission::FLEX_SCHEMAS_UPDATE).await?;
        let runtime = runtime(ctx)?;
        ensure_standalone_policy_field_exists(
            runtime,
            tenant.id,
            input.schema_id,
            &input.field_key,
        )
        .await?;

        let policy = FlexStandaloneFieldPolicy {
            classification: input.classification.into(),
            ai_export_allowed: input.ai_export_allowed,
        };
        crate::upsert_standalone_field_policy(
            runtime.db(),
            tenant.id,
            input.schema_id,
            &input.field_key,
            policy,
        )
        .await
        .map_err(map_standalone_field_policy_error)?;

        Ok(StandaloneFieldPolicyObject::from_resolution(
            input.schema_id,
            input.field_key,
            FlexStandaloneFieldPolicyResolution {
                policy,
                explicit: true,
            },
        ))
    }

    /// Remove explicit policy for one standalone field and restore the fail-closed default.
    async fn reset_standalone_field_policy(
        &self,
        ctx: &Context<'_>,
        input: ResetStandaloneFieldPolicyInput,
    ) -> Result<StandaloneFieldPolicyObject> {
        let (tenant, _) = require_access(ctx, Permission::FLEX_SCHEMAS_UPDATE).await?;
        let runtime = runtime(ctx)?;
        ensure_standalone_policy_field_exists(
            runtime,
            tenant.id,
            input.schema_id,
            &input.field_key,
        )
        .await?;

        crate::delete_standalone_field_policy(
            runtime.db(),
            tenant.id,
            input.schema_id,
            &input.field_key,
        )
        .await
        .map_err(map_standalone_field_policy_error)?;

        Ok(StandaloneFieldPolicyObject::from_resolution(
            input.schema_id,
            input.field_key,
            FlexStandaloneFieldPolicyResolution::default(),
        ))
    }

    /// Validate and persist attached custom-field values for one real donor instance.
    async fn update_attached_values(
        &self,
        ctx: &Context<'_>,
        input: UpdateAttachedValuesInput,
        idempotency_key: Option<String>,
    ) -> Result<AttachedValuesObject> {
        let (_, auth, entity_type) =
            require_attached_access(ctx, Permission::FLEX_ENTRIES_UPDATE, input.entity_type)
                .await?;
        let runtime = runtime(ctx)?;
        let values = runtime
            .attached_values()
            .update_values(
                super::attached_values_context(&auth, input.locale, idempotency_key),
                &entity_type,
                input.entity_id,
                input.values,
            )
            .await
            .map_err(super::map_attached_values_command_error)?;

        Ok(AttachedValuesObject {
            entity_type,
            entity_id: input.entity_id,
            values,
        })
    }

    /// Remove all attached custom-field values for one real donor instance.
    async fn delete_attached_values(
        &self,
        ctx: &Context<'_>,
        entity_type: Option<String>,
        entity_id: Uuid,
        idempotency_key: Option<String>,
    ) -> Result<DeleteFlexPayload> {
        let (_, auth, entity_type) =
            require_attached_access(ctx, Permission::FLEX_ENTRIES_DELETE, entity_type).await?;
        let runtime = runtime(ctx)?;

        runtime
            .attached_values()
            .delete_values(
                super::attached_values_context(
                    &auth,
                    rustok_api::PLATFORM_FALLBACK_LOCALE.to_owned(),
                    idempotency_key,
                ),
                &entity_type,
                entity_id,
            )
            .await
            .map_err(super::map_attached_values_command_error)?;

        Ok(DeleteFlexPayload { success: true })
    }

    /// Create a standalone Flex schema.
    async fn create_flex_schema(
        &self,
        ctx: &Context<'_>,
        input: CreateFlexSchemaInput,
        locale: Option<String>,
    ) -> Result<FlexSchemaObject> {
        let (tenant, auth) = require_access(ctx, Permission::FLEX_SCHEMAS_CREATE).await?;
        let service = runtime(ctx)?.standalone_service();

        let (view, _event) = crate::create_schema_with_event(
            service.as_ref(),
            tenant.id,
            &super::standalone_locale(ctx, locale.as_deref())?,
            Some(auth.user_id),
            CreateFlexSchemaCommand {
                slug: input.slug,
                name: input.name,
                description: input.description,
                fields_config: parse_fields_config(input.fields_config)?,
                settings: input.settings,
                is_active: input.is_active,
            },
        )
        .await
        .map_err(map_flex_error)?;

        Ok(FlexSchemaObject::from(view))
    }

    /// Update a standalone Flex schema.
    async fn update_flex_schema(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        input: UpdateFlexSchemaInput,
        locale: Option<String>,
    ) -> Result<FlexSchemaObject> {
        let (tenant, auth) = require_access(ctx, Permission::FLEX_SCHEMAS_UPDATE).await?;
        let service = runtime(ctx)?.standalone_service();

        let (view, _event) = crate::update_schema_with_event(
            service.as_ref(),
            tenant.id,
            &super::standalone_locale(ctx, locale.as_deref())?,
            Some(auth.user_id),
            id,
            UpdateFlexSchemaCommand {
                name: input.name,
                description: input.description,
                fields_config: input.fields_config.map(parse_fields_config).transpose()?,
                settings: input.settings,
                is_active: input.is_active,
                verify_existing_values: input.verify_existing_values.unwrap_or(false),
            },
        )
        .await
        .map_err(map_flex_error)?;

        Ok(FlexSchemaObject::from(view))
    }

    /// Delete a standalone Flex schema.
    async fn delete_flex_schema(&self, ctx: &Context<'_>, id: Uuid) -> Result<DeleteFlexPayload> {
        let (tenant, auth) = require_access(ctx, Permission::FLEX_SCHEMAS_DELETE).await?;
        let service = runtime(ctx)?.standalone_service();

        let _event =
            crate::delete_schema_with_event(service.as_ref(), tenant.id, Some(auth.user_id), id)
                .await
                .map_err(map_flex_error)?;

        Ok(DeleteFlexPayload { success: true })
    }

    /// Create a standalone Flex entry.
    async fn create_flex_entry(
        &self,
        ctx: &Context<'_>,
        input: CreateFlexEntryInput,
        locale: Option<String>,
    ) -> Result<FlexEntryObject> {
        let (tenant, auth) = require_access(ctx, Permission::FLEX_ENTRIES_CREATE).await?;
        let service = runtime(ctx)?.standalone_service();

        let (view, _event) = crate::create_entry_with_event(
            service.as_ref(),
            tenant.id,
            &super::standalone_locale(ctx, locale.as_deref())?,
            Some(auth.user_id),
            CreateFlexEntryCommand {
                schema_id: input.schema_id,
                entity_type: input.entity_type,
                entity_id: input.entity_id,
                data: input.data,
                status: input.status,
            },
        )
        .await
        .map_err(map_flex_error)?;

        Ok(FlexEntryObject::from(view))
    }

    /// Update a standalone Flex entry.
    async fn update_flex_entry(
        &self,
        ctx: &Context<'_>,
        schema_id: Uuid,
        id: Uuid,
        input: UpdateFlexEntryInput,
        locale: Option<String>,
    ) -> Result<FlexEntryObject> {
        let (tenant, auth) = require_access(ctx, Permission::FLEX_ENTRIES_UPDATE).await?;
        let service = runtime(ctx)?.standalone_service();

        let (view, _event) = crate::update_entry_with_event(
            service.as_ref(),
            tenant.id,
            &super::standalone_locale(ctx, locale.as_deref())?,
            Some(auth.user_id),
            schema_id,
            id,
            UpdateFlexEntryCommand {
                data: input.data,
                status: input.status,
            },
        )
        .await
        .map_err(map_flex_error)?;

        Ok(FlexEntryObject::from(view))
    }

    /// Delete a standalone Flex entry.
    async fn delete_flex_entry(
        &self,
        ctx: &Context<'_>,
        schema_id: Uuid,
        id: Uuid,
    ) -> Result<DeleteFlexPayload> {
        let (tenant, auth) = require_access(ctx, Permission::FLEX_ENTRIES_DELETE).await?;
        let service = runtime(ctx)?.standalone_service();

        let _event = crate::delete_entry_with_event(
            service.as_ref(),
            tenant.id,
            Some(auth.user_id),
            schema_id,
            id,
        )
        .await
        .map_err(map_flex_error)?;

        Ok(DeleteFlexPayload { success: true })
    }
}

async fn ensure_attached_policy_field_exists(
    runtime: &super::runtime::FlexGraphqlRuntime,
    tenant_id: Uuid,
    entity_type: &str,
    field_key: &str,
) -> Result<()> {
    let definitions = crate::list_field_definitions_with_cache(
        runtime.field_registry(),
        runtime.db(),
        runtime.field_definition_cache(),
        tenant_id,
        entity_type,
    )
    .await
    .map_err(map_flex_error)?;
    if definitions
        .iter()
        .any(|definition| definition.field_key == field_key)
    {
        return Ok(());
    }

    Err(bad_user_input(format!(
        "field_key `{field_key}` is not registered for attached donor `{entity_type}`"
    )))
}

async fn ensure_standalone_policy_field_exists(
    runtime: &super::runtime::FlexGraphqlRuntime,
    tenant_id: Uuid,
    schema_id: Uuid,
    field_key: &str,
) -> Result<()> {
    let schema = crate::find_schema(
        runtime.standalone_service().as_ref(),
        tenant_id,
        &crate::standalone_operation_locale(None, None).map_err(map_flex_error)?,
        schema_id,
    )
    .await
    .map_err(map_flex_error)?
    .ok_or_else(|| {
        bad_user_input(format!(
            "standalone Flex schema `{schema_id}` was not found"
        ))
    })?;
    if schema.fields_config.iter().any(|definition| {
        definition.field_key == field_key
            && crate::flex_standalone_translation_field_eligible(definition)
    }) {
        return Ok(());
    }

    Err(bad_user_input(format!(
        "field_key `{field_key}` is not an active localized Translation field in standalone schema `{schema_id}`"
    )))
}

async fn invalidate_field_def_cache(
    runtime: &super::runtime::FlexGraphqlRuntime,
    tenant_id: Uuid,
    entity_type: &str,
) {
    crate::invalidate_field_definition_cache(
        runtime.field_definition_cache(),
        tenant_id,
        entity_type,
    )
    .await;
}

fn parse_fields_config(
    value: serde_json::Value,
) -> Result<Vec<rustok_core::field_schema::FieldDefinition>> {
    crate::parse_field_definitions_config(value).map_err(|error| bad_user_input(error.message()))
}

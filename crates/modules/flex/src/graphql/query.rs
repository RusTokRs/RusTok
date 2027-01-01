use async_graphql::{Context, Object, Result};
use rustok_api::{Permission, graphql::PaginationInput};
use uuid::Uuid;

use super::{
    AttachedFieldPolicyObject, AttachedValuesObject, FieldDefinitionObject, FlexEntryObject,
    FlexSchemaObject, StandaloneFieldPolicyObject, attached_values_context, bad_user_input,
    map_flex_error, map_standalone_field_policy_error, require_access, require_attached_access,
    runtime::runtime,
};
use crate::FieldDefinitionView;

#[derive(Default)]
pub struct FlexQuery;

#[Object]
impl FlexQuery {
    /// List attached field definitions for the authenticated tenant.
    async fn field_definitions(
        &self,
        ctx: &Context<'_>,
        entity_type: Option<String>,
        #[graphql(default)] pagination: PaginationInput,
    ) -> Result<Vec<FieldDefinitionObject>> {
        let (tenant, auth, entity_type) =
            require_attached_access(ctx, Permission::FLEX_SCHEMAS_LIST, entity_type).await?;
        let runtime = runtime(ctx)?;

        let rows = runtime
            .read_definitions(
                attached_values_context(&auth, tenant.default_locale, None),
                &entity_type,
                flex_ports::FlexDefinitionLookup::All,
            )
            .await
            .map_err(super::map_flex_definition_read_error)?;

        paginate_rows(rows, &pagination)
    }

    /// Find one attached field definition by id for the requested entity type.
    async fn field_definition(
        &self,
        ctx: &Context<'_>,
        entity_type: Option<String>,
        id: Uuid,
    ) -> Result<Option<FieldDefinitionObject>> {
        let (tenant, auth, entity_type) =
            require_attached_access(ctx, Permission::FLEX_SCHEMAS_READ, entity_type).await?;
        let runtime = runtime(ctx)?;

        runtime
            .read_definitions(
                attached_values_context(&auth, tenant.default_locale, None),
                &entity_type,
                flex_ports::FlexDefinitionLookup::ById(id),
            )
            .await
            .map(|rows| rows.into_iter().next().map(FieldDefinitionObject::from))
            .map_err(super::map_flex_definition_read_error)
    }

    /// List effective classification / AI-export policy for the current donor field definitions.
    ///
    /// `explicit=false` means no policy row exists and the fail-closed default is in force.
    async fn attached_field_policies(
        &self,
        ctx: &Context<'_>,
        entity_type: Option<String>,
    ) -> Result<Vec<AttachedFieldPolicyObject>> {
        let (tenant, auth, entity_type) =
            require_attached_access(ctx, Permission::FLEX_SCHEMAS_LIST, entity_type).await?;
        let runtime = runtime(ctx)?;
        let definitions = runtime
            .read_definitions(
                attached_values_context(&auth, tenant.default_locale.clone(), None),
                &entity_type,
                flex_ports::FlexDefinitionLookup::All,
            )
            .await
            .map_err(super::map_flex_definition_read_error)?;
        let field_keys = definitions
            .into_iter()
            .map(|definition| definition.field_key)
            .collect::<Vec<_>>();
        let context = attached_values_context(&auth, tenant.default_locale, None);
        let mut resolutions = runtime
            .attached_policy_read()
            .read_attached_field_policies(context, &entity_type, &field_keys)
            .await
            .map_err(super::map_flex_attached_policy_read_error)?;

        field_keys
            .into_iter()
            .map(|field_key| {
                let resolution = resolutions.remove(&field_key).ok_or_else(|| {
                    super::map_flex_attached_policy_read_error(
                        rustok_api::PortError::invariant_violation(
                            "flex.attached_policy_incomplete",
                            "Flex attached policy result is incomplete",
                        ),
                    )
                })?;
                Ok(AttachedFieldPolicyObject::from_resolution(
                    entity_type.clone(),
                    field_key,
                    resolution,
                ))
            })
            .collect()
    }

    /// Resolve attached custom-field values for one real donor instance.
    async fn attached_values(
        &self,
        ctx: &Context<'_>,
        entity_type: Option<String>,
        entity_id: Uuid,
        preferred_locale: String,
    ) -> Result<AttachedValuesObject> {
        let (_, auth, entity_type) =
            require_attached_access(ctx, Permission::FLEX_ENTRIES_READ, entity_type).await?;
        let runtime = runtime(ctx)?;
        let context = attached_values_context(&auth, preferred_locale, None);
        let values = runtime
            .attached_values()
            .resolve_values(
                context,
                &entity_type,
                entity_id,
                rustok_api::PLATFORM_FALLBACK_LOCALE,
            )
            .await
            .map_err(map_flex_error)?;

        Ok(AttachedValuesObject {
            entity_type,
            entity_id,
            values,
        })
    }

    /// List standalone Flex schemas for the authenticated tenant.
    async fn flex_schemas(
        &self,
        ctx: &Context<'_>,
        locale: Option<String>,
    ) -> Result<Vec<FlexSchemaObject>> {
        let (tenant, _) = require_access(ctx, Permission::FLEX_SCHEMAS_LIST).await?;
        let service = runtime(ctx)?.standalone_service();

        crate::list_schemas(
            service.as_ref(),
            tenant.id,
            &super::standalone_locale(ctx, locale.as_deref())?,
        )
        .await
        .map(|rows| rows.into_iter().map(FlexSchemaObject::from).collect())
        .map_err(map_flex_error)
    }

    /// Find a single standalone Flex schema by id.
    async fn flex_schema(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        locale: Option<String>,
    ) -> Result<Option<FlexSchemaObject>> {
        let (tenant, _) = require_access(ctx, Permission::FLEX_SCHEMAS_READ).await?;
        let service = runtime(ctx)?.standalone_service();

        crate::find_schema(
            service.as_ref(),
            tenant.id,
            &super::standalone_locale(ctx, locale.as_deref())?,
            id,
        )
        .await
        .map(|row| row.map(FlexSchemaObject::from))
        .map_err(map_flex_error)
    }

    /// List effective classification / AI-export policy for localized fields in one standalone schema.
    ///
    /// `explicit=false` means no policy row exists and the fail-closed default is in force.
    async fn standalone_field_policies(
        &self,
        ctx: &Context<'_>,
        schema_id: Uuid,
    ) -> Result<Vec<StandaloneFieldPolicyObject>> {
        let (tenant, _) = require_access(ctx, Permission::FLEX_SCHEMAS_LIST).await?;
        let runtime = runtime(ctx)?;
        let schema = crate::find_schema(
            runtime.standalone_service().as_ref(),
            tenant.id,
            &super::standalone_locale(ctx, None)?,
            schema_id,
        )
        .await
        .map_err(map_flex_error)?
        .ok_or_else(|| {
            bad_user_input(format!(
                "standalone Flex schema `{schema_id}` was not found"
            ))
        })?;
        let field_keys = schema
            .fields_config
            .iter()
            .filter(|definition| crate::flex_standalone_translation_field_eligible(definition))
            .map(|definition| definition.field_key.clone())
            .collect::<Vec<_>>();
        let mut resolutions = crate::resolve_standalone_field_policy_resolutions(
            runtime.db(),
            tenant.id,
            schema_id,
            &field_keys,
        )
        .await
        .map_err(map_standalone_field_policy_error)?;

        Ok(field_keys
            .into_iter()
            .map(|field_key| {
                let resolution = resolutions.remove(&field_key).unwrap_or_default();
                StandaloneFieldPolicyObject::from_resolution(schema_id, field_key, resolution)
            })
            .collect())
    }

    /// List entries for a standalone Flex schema.
    async fn flex_entries(
        &self,
        ctx: &Context<'_>,
        schema_id: Uuid,
        locale: Option<String>,
    ) -> Result<Vec<FlexEntryObject>> {
        let (tenant, _) = require_access(ctx, Permission::FLEX_ENTRIES_LIST).await?;
        let service = runtime(ctx)?.standalone_service();

        crate::list_entries(
            service.as_ref(),
            tenant.id,
            &super::standalone_locale(ctx, locale.as_deref())?,
            schema_id,
        )
        .await
        .map(|rows| rows.into_iter().map(FlexEntryObject::from).collect())
        .map_err(map_flex_error)
    }

    /// Find a single standalone Flex entry by id.
    async fn flex_entry(
        &self,
        ctx: &Context<'_>,
        schema_id: Uuid,
        id: Uuid,
        locale: Option<String>,
    ) -> Result<Option<FlexEntryObject>> {
        let (tenant, _) = require_access(ctx, Permission::FLEX_ENTRIES_READ).await?;
        let service = runtime(ctx)?.standalone_service();

        crate::find_entry(
            service.as_ref(),
            tenant.id,
            &super::standalone_locale(ctx, locale.as_deref())?,
            schema_id,
            id,
        )
        .await
        .map(|row| row.map(FlexEntryObject::from))
        .map_err(map_flex_error)
    }
}

fn paginate_rows(
    rows: Vec<FieldDefinitionView>,
    pagination: &PaginationInput,
) -> Result<Vec<FieldDefinitionObject>> {
    let (offset, limit) = pagination.normalize()?;
    let start = offset as usize;
    if start >= rows.len() {
        return Ok(Vec::new());
    }

    let take_n = limit.max(0) as usize;
    Ok(rows
        .into_iter()
        .skip(start)
        .take(take_n)
        .map(FieldDefinitionObject::from)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::paginate_rows;
    use crate::FieldDefinitionView;
    use rustok_api::graphql::PaginationInput;
    use serde_json::json;
    use uuid::Uuid;

    fn row(idx: usize) -> FieldDefinitionView {
        FieldDefinitionView {
            id: Uuid::new_v4(),
            field_key: format!("k{idx}"),
            field_type: "text".to_string(),
            label: json!({"en": format!("k{idx}")}),
            description: None,
            is_localized: false,
            is_required: false,
            default_value: None,
            validation: None,
            position: idx as i32,
            is_active: true,
            created_at: chrono::Utc::now().to_rfc3339(),
            updated_at: chrono::Utc::now().to_rfc3339(),
        }
    }

    #[test]
    fn paginate_rows_respects_offset_and_limit() {
        let rows = (0..5).map(row).collect();
        let pagination = PaginationInput {
            offset: 1,
            limit: 2,
            ..Default::default()
        };

        let paged = paginate_rows(rows, &pagination).expect("pagination should succeed");
        assert_eq!(paged.len(), 2);
        assert_eq!(paged[0].position, 1);
        assert_eq!(paged[1].position, 2);
    }

    #[test]
    fn paginate_rows_returns_empty_when_offset_out_of_range() {
        let rows = (0..3).map(row).collect();
        let pagination = PaginationInput {
            offset: 100,
            limit: 10,
            ..Default::default()
        };

        let paged = paginate_rows(rows, &pagination).expect("pagination should succeed");
        assert!(paged.is_empty());
    }
}

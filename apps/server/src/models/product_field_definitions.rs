//! High-level model helpers for `product_field_definitions`.

use sea_orm::prelude::*;

use rustok_core::field_schema::FieldDefinition;

pub use super::_entities::product_field_definitions::{
    ActiveModel, Column, Entity, Model, Relation,
};

// Maximum number of field definitions per entity type per tenant.
// Enforced in `ProductFieldService::create`.
pub const MAX_FIELDS_PER_TENANT: usize = flex_ports::MAX_FLEX_ATTACHED_FIELDS;

impl Entity {
    /// Load all active definitions for a tenant, ordered by position.
    pub async fn find_active_by_tenant<C>(db: &C, tenant_id: Uuid) -> Result<Vec<Model>, DbErr>
    where
        C: sea_orm::ConnectionTrait,
    {
        use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

        Self::find()
            .filter(Column::TenantId.eq(tenant_id))
            .filter(Column::IsActive.eq(true))
            .order_by_asc(Column::Position)
            .order_by_asc(Column::FieldKey)
            .limit((MAX_FIELDS_PER_TENANT + 1) as u64)
            .all(db)
            .await
    }
}

flex::impl_field_definition_source!(Model);

impl Model {
    /// Convert a DB row into the portable `FieldDefinition` DTO.
    pub fn into_field_definition(self) -> Result<FieldDefinition, flex::FieldDefinitionError> {
        flex::field_definition_from_source(&self)
    }
}

/// The historical adapter uses the canonical Flex command DTOs unchanged.
pub use flex::{
    CreateFieldDefinitionCommand as CreateFieldDefinitionInput,
    UpdateFieldDefinitionCommand as UpdateFieldDefinitionInput,
};

pub async fn create_field_definition_cache_generation_table(
    manager: &sea_orm_migration::SchemaManager<'_>,
) -> Result<(), sea_orm::DbErr> {
    flex::cache_generation::create_field_definition_cache_generation_table(manager).await
}

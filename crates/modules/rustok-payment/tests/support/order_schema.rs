use rustok_order::entities::{
    order, order_adjustment, order_change, order_line_item, order_line_item_translation,
    order_return, order_return_item, order_tax_line,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Schema};

mod order_field_definitions {
    rustok_core::define_field_definitions_entity!("order_field_definitions");
}

pub async fn ensure_order_schema(db: &DatabaseConnection) {
    if db.get_database_backend() != DbBackend::Sqlite {
        return;
    }

    let builder = db.get_database_backend();
    let schema = Schema::new(builder);
    let tenants_table = sea_orm::sea_query::Table::create()
        .table(sea_orm::sea_query::Alias::new("tenants"))
        .if_not_exists()
        .col(
            sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new("id"))
                .uuid()
                .not_null()
                .primary_key(),
        )
        .col(
            sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new("default_locale"))
                .string_len(32)
                .not_null()
                .default("en"),
        )
        .col(
            sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new("is_active"))
                .boolean()
                .not_null()
                .default(true),
        )
        .col(
            sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new("updated_at"))
                .timestamp_with_time_zone()
                .not_null()
                .default(sea_orm::sea_query::Expr::current_timestamp()),
        )
        .to_owned();
    db.execute_raw(builder.build(&tenants_table))
        .await
        .expect("physical Order namespace table should exist");

    for statement in [
        schema.create_table_from_entity(order::Entity),
        schema.create_table_from_entity(order_line_item::Entity),
        schema.create_table_from_entity(order_line_item_translation::Entity),
        schema.create_table_from_entity(order_adjustment::Entity),
        schema.create_table_from_entity(order_tax_line::Entity),
        schema.create_table_from_entity(order_change::Entity),
        schema.create_table_from_entity(order_return::Entity),
        schema.create_table_from_entity(order_return_item::Entity),
        schema.create_table_from_entity(order_field_definitions::Entity),
    ] {
        crate::support::create_entity_table(db, &builder, statement).await;
    }

    // This detached Payment/Order fixture owns its concrete schema
    // prerequisites. When composing the real module graph, use the owner
    // migrations rather than installing native tables through the public SDK.
    let table = rustok_core::field_schema::generation::FIELD_DEFINITION_CACHE_GENERATION_TABLE;
    db.execute_unprepared(&format!(
        "CREATE TABLE IF NOT EXISTS {table} (id INTEGER PRIMARY KEY, generation BIGINT NOT NULL, updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
         INSERT INTO {table} (id, generation) VALUES (1, 0) ON CONFLICT(id) DO NOTHING"
    )).await.expect("seed detached native field generation fixture");

    let attached_table = sea_orm::sea_query::Table::create()
        .table(sea_orm::sea_query::Alias::new(
            "flex_attached_localized_values",
        ))
        .if_not_exists()
        .col(
            sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new("id"))
                .uuid()
                .not_null()
                .primary_key(),
        )
        .col(
            sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new("tenant_id"))
                .uuid()
                .not_null(),
        )
        .col(
            sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new("entity_type"))
                .string_len(64)
                .not_null(),
        )
        .col(
            sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new("entity_id"))
                .uuid()
                .not_null(),
        )
        .col(
            sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new("field_key"))
                .string_len(128)
                .not_null(),
        )
        .col(
            sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new("locale"))
                .string_len(32)
                .not_null(),
        )
        .col(
            sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new("value"))
                .json_binary()
                .not_null(),
        )
        .col(
            sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new("created_at"))
                .timestamp_with_time_zone()
                .not_null()
                .default(sea_orm::sea_query::Expr::current_timestamp()),
        )
        .col(
            sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new("updated_at"))
                .timestamp_with_time_zone()
                .not_null()
                .default(sea_orm::sea_query::Expr::current_timestamp()),
        )
        .to_owned();
    db.execute_raw(builder.build(&attached_table))
        .await
        .expect("flex attached localized values table should be created");
}

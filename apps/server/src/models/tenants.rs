use sea_orm::EntityTrait;
use sea_orm::prelude::*;

pub use rustok_tenant::entities::tenant::{self, ActiveModel, Column, Entity, Model, Relation};

pub async fn find_by_id(db: &DatabaseConnection, id: Uuid) -> Result<Option<Model>, DbErr> {
    <Entity as EntityTrait>::find_by_id(id).one(db).await
}

pub async fn find_by_slug(db: &DatabaseConnection, slug: &str) -> Result<Option<Model>, DbErr> {
    Entity::find().filter(Column::Slug.eq(slug)).one(db).await
}

pub async fn find_active(db: &DatabaseConnection) -> Result<Vec<Model>, DbErr> {
    Entity::find()
        .filter(Column::IsActive.eq(true))
        .all(db)
        .await
}

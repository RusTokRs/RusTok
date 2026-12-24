//! Migration-backed fixtures shared by the configured PostgreSQL projection tests.
//!
//! These scenarios apply complete owner schemas and actual prerequisites.

pub(crate) mod schema;

pub mod comments;

use rustok_blog::BlogModule;
use rustok_core::MigrationSource;
use sea_orm::{DatabaseConnection, DbErr};

pub async fn apply_blog_schema(db: &DatabaseConnection) -> Result<(), DbErr> {
    schema::apply_blog_schema(db, BlogModule.migrations()).await
}

#[allow(dead_code)]
pub fn native_channel_runtime(db: &sea_orm::DatabaseConnection) -> rustok_blog::BlogChannelRuntime {
    rustok_blog::BlogChannelRuntime::new(
        rustok_blog::BlogChannelAvailability::from_port(
            rustok_channel::ports::in_process_active_selection_port(db.clone()),
        ),
        Some(rustok_channel::ports::in_process_channel_write_reference_port()),
    )
}

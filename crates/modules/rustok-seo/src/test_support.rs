/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use sea_orm::{ConnectionTrait, DatabaseConnection};
use sea_orm_migration::{MigrationTrait, SchemaManager};

/// Provision the Forum schema and its database prerequisites for the isolated
/// runtime. Forum migrations reference Taxonomy tables even when its optional
/// runtime adapter is not mounted.
pub(crate) async fn run_isolated_forum_migrations(db: &DatabaseConnection) {
    let manager = SchemaManager::new(db);
    rustok_outbox::SysEventsMigration
        .up(&manager)
        .await
        .expect("outbox migration should apply");
    db.execute_unprepared(
        "CREATE TABLE IF NOT EXISTS users (
            id TEXT NOT NULL PRIMARY KEY,
            tenant_id TEXT NOT NULL
        );",
    )
    .await
    .expect("users table fixture should apply");
    flex::cache_generation::create_field_definition_cache_generation_table(&manager)
        .await
        .expect("Flex cache generation table should exist before Forum triggers");
    for migration in rustok_taxonomy::migrations::migrations() {
        migration
            .up(&manager)
            .await
            .unwrap_or_else(|err| panic!("taxonomy migration {}: {err}", migration.name()));
    }
    for migration in rustok_forum::migrations::migrations() {
        migration
            .up(&manager)
            .await
            .expect("forum migration should apply");
    }
}

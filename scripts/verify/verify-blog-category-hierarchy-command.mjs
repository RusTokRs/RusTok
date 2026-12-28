#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";

const root = path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT || process.cwd());
const failures = [];

function read(relative) {
  const target = path.join(root, relative);
  if (!fs.existsSync(target)) {
    failures.push(`${relative}: expected file is missing`);
    return "";
  }
  return fs.readFileSync(target, "utf8");
}

function requireMarkers(relative, markers) {
  const source = read(relative);
  for (const marker of markers) {
    if (!source.includes(marker)) {
      failures.push(`${relative}: missing ${marker}`);
    }
  }
  return source;
}

function rejectMarkers(relative, markers) {
  const source = read(relative);
  for (const marker of markers) {
    if (source.includes(marker)) {
      failures.push(`${relative}: forbidden ${marker}`);
    }
  }
  return source;
}

function segment(source, startMarker, endMarker) {
  const start = source.indexOf(startMarker);
  if (start < 0) return "";
  const end = endMarker ? source.indexOf(endMarker, start + startMarker.length) : -1;
  return source.slice(start, end < 0 ? source.length : end);
}

const dto = requireMarkers("crates/modules/rustok-blog/src/dto/category.rs", [
  "pub struct CreateCategoryInput",
  "pub parent_id: Option<Uuid>",
  "pub position: Option<i32>",
  "pub struct UpdateCategoryInput",
  "pub settings: Option<serde_json::Value>",
  "pub struct CategoryResponse",
]);
const updateDto = segment(dto, "pub struct UpdateCategoryInput", "pub struct CategoryResponse");
if (updateDto.includes("position:")) {
  failures.push("crates/modules/rustok-blog/src/dto/category.rs: UpdateCategoryInput must not contain hierarchy position");
}
rejectMarkers("crates/modules/rustok-blog/src/dto/category.rs", [
  "Compatibility field retained for decoding only",
  "compatibility decoding",
]);

requireMarkers("crates/modules/rustok-blog/src/dto/category_command.rs", [
  "pub struct MoveCategoryInput",
  "pub parent_id: Option<Uuid>",
  "pub position: u32",
  "pub struct CategoryPlacementResponse",
  "pub depth: i32",
  "MAX_BLOG_CATEGORY_TREE_NODES",
]);

const categoryService = requireMarkers("crates/modules/rustok-blog/src/services/category/commands/copy.rs", [
  ".lock_category_hierarchy_writer_in_tx(&txn, storage)",
  "ensure_category_tree_capacity_in_tx(&txn, storage).await?",
  "ensure_hierarchy_coverage_in_tx(&*self.taxonomy_port, &txn, storage).await?",
  "category_taxonomy_sync::sync_category_copy_in_tx(",
  "canonicalize_siblings_for_insert_in_tx(",
  "publish_blog_reindex_in_tx(&txn, storage, security.user_id)",
  "Blog category tree cannot exceed",
  "Category position cannot be negative",
  "normalize_term_route_key",
  "storage: rustok_api::StorageScope",
  ".insert_on::<blog_category::Entity>(",
  ".filter(storage.predicate::<blog_category::Entity>())",
  "publish_bound_in_tx(",
]);
// Each write path must retain the same authenticated StorageScope. A
// marker in the update path must not accidentally satisfy the create gate.
function requireOrdered(source, markers, label) {
  let previous = -1;
  for (const marker of markers) {
    const index = source.indexOf(marker, previous + 1);
    if (index < 0) {
      failures.push(`${label}: missing or unordered ${marker}`);
      return;
    }
    previous = index;
  }
}
const createBody = segment(categoryService, "pub async fn create(", "async fn count_siblings(");
requireOrdered(createBody, [
  "lock_category_hierarchy_writer_in_tx(&txn, storage)",
  "ensure_category_tree_capacity_in_tx(&txn, storage).await?",
  "ensure_hierarchy_coverage_in_tx(&*self.taxonomy_port, &txn, storage).await?",
  ".insert_on::<blog_category::Entity>(",
  "category_taxonomy_sync::sync_category_copy_in_tx(",
  "canonicalize_siblings_for_insert_in_tx(",
  "publish_blog_reindex_in_tx(&txn, storage, security.user_id)",
  "txn.commit().await",
], "Blog Category create transaction");
const updateBody = segment(categoryService, "pub async fn update(", "pub(crate) async fn ensure_exists_in_tx");
requireOrdered(updateBody, [
  "lock_category_hierarchy_writer_in_tx(&txn, storage)",
  ".filter(storage.predicate::<blog_category::Entity>())",
  "publish_blog_reindex_in_tx(&txn, storage, security.user_id)",
  "txn.commit().await",
], "Blog Category localized update transaction");
if (updateBody.includes("input.position") || updateBody.includes("Category position is structural")) {
  failures.push("crates/modules/rustok-blog/src/services/category/commands/copy.rs: localized update must not accept or reject structural position");
}
rejectMarkers("crates/modules/rustok-blog/src/services/category/commands/copy.rs", [
  "lock_category_tree_in_tx",
  'format!("blog-category-tree:{tenant_id}")',
  "pub async fn delete(",
]);

const commandService = requireMarkers("crates/modules/rustok-blog/src/services/category/commands/placement.rs", [
  "pub struct CategoryCommandService",
  "pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self",
  "Resource::BlogCategories, Action::Manage",
  ".lock_category_hierarchy_writer_in_tx(&txn, storage)",
  ".load_scoped_categories(",
  "storage: rustok_api::StorageScope",
  "load_categories_in_tx(&txn, storage)",
  ".reorder_category_siblings_in_tx(",
  ".move_category_in_tx(",
  "validate_and_compute_depths(&parent_by_id)",
  "parent_by_id.insert(category_id, input.parent_id)",
  "persist_sibling_order(",
  "persist_descendant_depth_changes(",
  "DomainEvent::ReindexRequested",
  "self.event_bus",
  "publish_bound_in_tx(",
  "txn.commit().await?",
]);
// Reparenting must call the Taxonomy move command; the sibling reorder API
// intentionally refuses to admit identities from another parent.
const crossParentMove = segment(
  commandService,
  "if source_parent_id == input.parent_id {",
  "updated.extend(persist_descendant_depth_changes(",
);
if (!crossParentMove.includes(".move_category_in_tx(")) {
  failures.push("category move must delegate cross-parent mutations to Taxonomy owner");
}
if (crossParentMove.includes("source_siblings,") || crossParentMove.includes("target_siblings,")) {
  failures.push("category move must not reparent through sibling reorder snapshots");
}
rejectMarkers("crates/modules/rustok-blog/src/services/category/commands/placement.rs", [
  "lock_category_tree_in_tx",
  "pg_advisory_xact_lock",
]);

requireOrdered(commandService, [
  ".lock_category_hierarchy_writer_in_tx(&txn, storage)",
  "load_categories_in_tx(&txn, storage)",
  ".publish_bound_in_tx(",
  "&txn,",
  "storage,",
  "security.user_id,",
  "DomainEvent::ReindexRequested",
  "txn.commit().await?",
], "Blog Category structural transaction");

const deleteCleanup = requireMarkers("crates/modules/rustok-blog/src/services/category/commands/delete.rs", [
  "impl BlogCategoryDeleteCleanupPort for BlogCategoryDeleteCleanup",
  ".lock_category_hierarchy_writer_in_tx(txn, storage)",
  ".delete_category_placement_and_compact_in_tx(",
  "detach_category_from_posts_in_tx(",
  "blog_category::Entity::delete_many()",
  ".filter(storage.predicate::<blog_category::Entity>())",
  "blog_category::Column::Revision.eq(category.revision)",
  "publish_bound_in_tx(",
  "self.capability_cleanup",
]);
requireOrdered(deleteCleanup, [
  ".lock_category_hierarchy_writer_in_tx(txn, storage)",
  ".delete_category_placement_and_compact_in_tx(",
  "blog_category::Entity::delete_many()",
  ".filter(storage.predicate::<blog_category::Entity>())",
  ".publish_bound_in_tx(",
  "txn,",
  "storage,",
  "self.actor_id,",
  "DomainEvent::ReindexRequested",
], "Blog Category deletion transaction");
rejectMarkers("crates/modules/rustok-blog/src/services/category/commands/delete.rs", [
  "ensure_category_is_leaf_in_tx",
  "canonicalize_siblings_in_tx",
  "blog_category_translation::",
]);

const categoryOwnerPath = "crates/modules/rustok-blog/src/services/category/owner.rs";
const deleteCategory = segment(read(categoryOwnerPath), "pub async fn delete(", "pub async fn list(");
const cleanupAdmission = /let\s+capability_cleanup\s*=\s*self\s*\.category_delete_cleanup\s*\.clone\(\)\s*\.ok_or\(BlogError::CategoryCleanupUnavailable\)\?;/.exec(deleteCategory);
const cleanupConstruction = deleteCategory.indexOf("BlogCategoryDeleteCleanup::new(");
const ownerDelete = deleteCategory.indexOf(".delete_module_category_with_cleanup(");
if (!cleanupAdmission || cleanupConstruction < cleanupAdmission.index || ownerDelete < cleanupConstruction) {
  failures.push(`${categoryOwnerPath}: delete must require host-composed cleanup before invoking Taxonomy`);
}
requireMarkers("crates/modules/rustok-blog/src/error/mod.rs", [
  "BlogError::CategoryCleanupUnavailable => RichError::new(",
  '.with_error_code("BLOG_CATEGORY_CLEANUP_UNAVAILABLE")',
]);

requireMarkers("crates/modules/rustok-content-orchestration/src/blog_taxonomy.rs", [
  "impl BlogTaxonomyPort for BlogTaxonomyAdapter",
  "TaxonomyOwnerCategoryReader::load_scoped_categories_in_strict(",
  "rustok_taxonomy::reorder_module_category_siblings_in_tx(",
  "rustok_taxonomy::move_module_category_in_tx(",
  "rustok_taxonomy::delete_module_category_placement_and_compact_in_tx(",
  ".delete_module_category_with_cleanup(",
]);

const entity = requireMarkers("crates/modules/rustok-blog/src/entities/blog_category.rs", [
  "pub struct Model",
  "pub id: Uuid",
  "pub settings: Json",
  "pub revision: i64",
]);
rejectMarkers("crates/modules/rustok-blog/src/entities/blog_category.rs", [
  "parent_id",
  "position",
  "depth",
  "pub tenant_id:",
]);

// The registered migration delegates the schema to table and backend owners.
// Check each invariant at its actual source rather than relying on the obsolete
// all-in-one migration file (which would reject the canonical split).
const migrationSchema = "crates/modules/rustok-blog/src/migrations/m20261029_000001_create_blog_schema/schema";
const categoryTable = requireMarkers(`${migrationSchema}/tables/categories.rs`, [
  "Table::create()",
  ".table(BlogCategories::Table)",
  "ColumnDef::new(BlogCategories::TenantId)",
  'name("uq_blog_categories_tenant_id")',
]);
const postgresSettings = requireMarkers(`${migrationSchema}/postgres.rs`, [
  "jsonb_typeof(settings) = 'object'",
  "octet_length(settings::text)",
]);
const sqliteSettings = requireMarkers(`${migrationSchema}/sqlite.rs`, [
  "blog_categories_settings_contract_insert",
  "blog_categories_settings_contract_update",
]);
const blogCategoryDef = segment(categoryTable, ".table(BlogCategories::Table)", ".to_owned()");
if (blogCategoryDef.includes("ParentId") || blogCategoryDef.includes("Position") || blogCategoryDef.includes("Depth")) {
  failures.push("BlogCategories table definition must not contain legacy hierarchy columns (ParentId, Position, Depth)");
}

const settingsContract = postgresSettings + '\n' + sqliteSettings;
requireMarkers("crates/modules/rustok-blog/src/domain/mod.rs", [
  "pub use crate::migrations::BLOG_CATEGORY_SETTINGS_MAX_BYTES;",
]);
requireMarkers("crates/modules/rustok-blog/src/migrations/mod.rs", [
  "BLOG_CATEGORY_SETTINGS_MAX_BYTES: usize = 64 * 1024",
  "mod m20261029_000001_create_blog_schema;",
  "Box::new(m20261029_000001_create_blog_schema::Migration)",
  '"m20261029_000001_create_blog_schema"',
]);
if (settingsContract.includes("pg_column_size(settings)")) {
  failures.push("Blog Category settings contract must guard logical JSON size, not compressed PostgreSQL storage size");
}

const controller = requireMarkers("crates/modules/rustok-blog/src/controllers/categories.rs", [
  "runtime.category_command_service()",
  'path = "/api/blog/categories/{id}/move"',
  "request_body = MoveCategoryInput",
  "binding: rustok_api::bound_table::RequestStorage",
  "binding.scope.matches_actor(auth)",
  "ensure_blog_module_enabled(&runtime, binding.scope).await?",
  "ensure_category_permission(&binding, &auth, Action::Manage)?;",
  ".move_category(binding.scope, id, security_context(&auth), input)",
]);

const moveEndpoint = segment(controller, "pub async fn move_category(", "pub async fn delete_category(");
requireOrdered(moveEndpoint, [
  "ensure_blog_module_enabled(&runtime, binding.scope).await?",
  "ensure_category_permission(&binding, &auth, Action::Manage)?;",
  ".move_category(binding.scope, id, security_context(&auth), input)",
], "Blog Category HTTP move bound authority");

requireMarkers("crates/modules/rustok-blog/src/controllers/mod.rs", [
  '"/api/blog/categories/{id}/move"',
  "post(categories::move_category)",
]);

requireMarkers("crates/modules/rustok-blog/src/controllers/openapi.rs", [
  "crate::controllers::categories::move_category",
  "crate::dto::MoveCategoryInput",
  "crate::dto::CategoryPlacementResponse",
  "crate::dto::MoveCategoryResponse",
]);

const hierarchyTests = requireMarkers("crates/modules/rustok-blog/tests/category_hierarchy.rs", [
  "CategoryCommandService::new(db.clone(), event_bus)",
  "create_inserts_at_dense_sibling_index_and_rejects_out_of_range_position",
  "move_reparents_subtree_and_failed_moves_leave_tree_unchanged",
  "localized update should not be a hierarchy placement write path",
  "child should move under the second root",
  "child should move to the root level",
  "a category cannot become its own parent",
  "a category cannot move beneath its own descendant",
  "cross-tenant parent must be rejected",
  "delete_rejects_non_leaf_and_compacts_remaining_siblings",
]);
if (hierarchyTests.includes("position: Some(7)") || hierarchyTests.includes("Compatibility field retained for decoding only")) {
  failures.push("crates/modules/rustok-blog/tests/category_hierarchy.rs: stale UpdateCategoryInput compatibility field usage");
}

requireMarkers("crates/modules/rustok-blog/tests/category_taxonomy_delete_lifecycle.rs", [
  "delete_removes_blog_binding_and_taxonomy_owner_and_replays_sibling_position",
  "host_cleanup_failure_rolls_back_blog_and_taxonomy_deletion",
]);

requireMarkers("crates/modules/rustok-blog/tests/category_taxonomy_mutation_response_cutover.rs", [
  "update_response_comes_from_taxonomy_without_requiring_read_permission",
]);
const responseCutover = read("crates/modules/rustok-blog/tests/category_taxonomy_mutation_response_cutover.rs");
if (responseCutover.includes("position: None")) {
  failures.push("crates/modules/rustok-blog/tests/category_taxonomy_mutation_response_cutover.rs: stale UpdateCategoryInput.position fixture field");
}

requireMarkers("crates/modules/rustok-blog/docs/category-hierarchy-contract.md", [
  "Taxonomy owns canonical Blog Category hierarchy placement",
  "`UpdateCategoryInput` contains no hierarchy fields",
  "POST /api/blog/categories/{id}/move",
  "zero-based insertion index",
  "maximum of 512 nodes",
  "leaf-only",
  "ON DELETE RESTRICT",
  "projection-neutral",
  "compacts the remaining canonical Taxonomy sibling positions",
  "one owner-side write path",
  "recompute response `depth` from the canonical Taxonomy parent map",
  "Structural moves do not rewrite localized category rows",
]);

rejectMarkers("crates/modules/rustok-blog/docs/category-hierarchy-contract.md", [
  "retained only for compatibility",
  "compatibility decoding",
]);

if (failures.length > 0) {
  console.error("Blog category hierarchy current-contract verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("Blog category hierarchy current-contract verification passed");

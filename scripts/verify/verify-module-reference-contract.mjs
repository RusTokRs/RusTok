import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  blogProductionCode,
  hasBlogProjectionRegistration,
  hasBlogProjectionRevisionIncrement,
  hasBlogProjectionRevisionWrite,
} from "./blog-comment-projection-wiring.mjs";
import { maskRustNonCode } from "./native-module-layout.mjs";

const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const failures = [];

function read(path) {
  return readFileSync(join(repoRoot, path), "utf8");
}
function fail(message) {
  failures.push(message);
}
function readTree(path) {
  const root = join(repoRoot, path);
  if (!existsSync(root)) return "";
  const out = [];
  for (const entry of readdirSync(root, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
    const full = join(repoRoot, path, entry.name);
    if (entry.isDirectory()) out.push(readTree(join(path, entry.name)));
    else if (entry.isFile() && entry.name.endsWith(".rs")) out.push(readFileSync(full, "utf8"));
  }
  return out.join("\n");
}
function requireAllSource(path, source, markers) {
  for (const marker of markers) {
    if (marker instanceof RegExp) {
      if (!marker.test(source)) fail(`${path}: missing reference invariant marker ${marker}`);
      continue;
    }
    if (!source.includes(marker)) fail(`${path}: missing reference invariant marker ${marker}`);
  }
}

function requireAll(path, markers) {
  const source = read(path);
  for (const marker of markers) {
    if (marker instanceof RegExp) {
      if (!marker.test(source)) fail(`${path}: missing reference invariant marker ${marker}`);
      continue;
    }
    if (!source.includes(marker)) fail(`${path}: missing reference invariant marker ${marker}`);
  }
}
function forbid(path, markers) {
  const source = read(path);
  for (const marker of markers) {
    if (source.includes(marker)) fail(`${path}: forbidden reference-module pattern ${marker}`);
  }
}
function forbidSource(path, source, markers) {
  for (const marker of markers) {
    if (source.includes(marker)) fail(`${path}: forbidden reference-module pattern ${marker}`);
  }
}
function requireOrdered(path, before, after, source = read(path)) {
  const beforeIndex = source.indexOf(before);
  const afterIndex = source.indexOf(after, beforeIndex === -1 ? 0 : beforeIndex);
  if (beforeIndex === -1) fail(`${path}: missing ordered invariant marker ${before}`);
  else if (afterIndex === -1) fail(`${path}: missing ordered invariant marker ${after}`);
  else if (beforeIndex >= afterIndex) {
    fail(`${path}: expected ${before} before ${after}`);
  }
}
function rustFiles(path) {
  const root = join(repoRoot, path);
  const out = [];
  for (const entry of readdirSync(root, { withFileTypes: true })) {
    const full = join(root, entry.name);
    if (entry.isDirectory()) {
      out.push(...rustFiles(relative(repoRoot, full).replaceAll("\\", "/")));
    } else if (entry.isFile() && entry.name.endsWith(".rs")) {
      out.push(relative(repoRoot, full).replaceAll("\\", "/"));
    }
  }
  return out;
}

const commentServiceSource =
  read("crates/modules/rustok-blog/src/services/comment.rs") +
  "\n" +
  readTree("crates/modules/rustok-blog/src/services/comment");
const tagServiceSource =
  read("crates/modules/rustok-blog/src/services/tag.rs") +
  "\n" +
  readTree("crates/modules/rustok-blog/src/services/tag");
const categoryServicePath = "crates/modules/rustok-blog/src/services/category/commands/copy.rs";
const categoryMovePath = "crates/modules/rustok-blog/src/services/category/commands/placement.rs";
const categoryDeletePath = "crates/modules/rustok-blog/src/services/category/commands/delete.rs";
const categoryHierarchyLock = ".lock_category_hierarchy_writer_in_tx(&txn, tenant_id)";
const categoryUpdateSource = (read(categoryServicePath).split("pub async fn update(")[1] ?? "")
  .split("pub(crate) async fn ensure_exists_in_tx(")[0];

const legacyCategoryTranslationEntity =
  join(repoRoot, "crates/modules/rustok-blog/src/entities/blog_category_translation.rs");
if (existsSync(legacyCategoryTranslationEntity)) {
  fail(
    "crates/modules/rustok-blog/src/entities/blog_category_translation.rs: retired Blog category translation entity must not exist",
  );
}

requireAll("crates/modules/rustok-blog/build.rs", [
  "fn main() -> Result<(), Box<dyn Error>>",
  'std::env::var("CARGO_MANIFEST_DIR")?',
  "fs::create_dir_all(parent)?",
  "fs::write(&bootstrap, content)?",
]);
forbid("crates/modules/rustok-blog/build.rs", [
  'std::env::var("CARGO_MANIFEST_DIR").expect(',
  "fs::read(&src).unwrap_or_default()",
  "let _ = fs::create_dir_all",
  "let _ = fs::write",
]);

const postDtoPath = "crates/modules/rustok-blog/src/dto/post.rs";
const postDtoCode = maskRustNonCode(read(postDtoPath));
for (const input of ["CreatePostInput", "UpdatePostCommand"]) {
  const declaration = (postDtoCode.split(`pub struct ${input} {`)[1] ?? "").split("}")[0];
  if (!/\bpub command_id:\s*Uuid\s*,/.test(declaration)) {
    fail(`${postDtoPath}: ${input} must require pub command_id: Uuid`);
  }
}
requireAll(postDtoPath, [
  "pub excerpt: Patch<String>",
  "pub category_id: Patch<Uuid>",
  "pub featured_image_url: Patch<String>",
  "pub seo_title: Patch<String>",
  "pub seo_description: Patch<String>",
  "pub version: i32",
  "pub sort_by: Option<PostSortField>",
  "pub sort_order: Option<PostSortOrder>",
]);
forbid("crates/modules/rustok-blog/src/dto/post.rs", [
  "pub version: Option<i32>",
  "pub search: Option<String>",
]);

const postCommandsPath = "crates/modules/rustok-blog/src/services/post/commands.rs";
const postCommandsCode = maskRustNonCode(read(postCommandsPath));
const updateAuth = (postCommandsCode.split("async fn authorize_post_update(")[1] ?? "")
  .split("async fn update_post_in_tx(")[0];
const postUpdateScope = "enforce_scope(security, Resource::BlogPosts, Action::Update)?;";
const postUpdateLookup = "let post = self.find_post(tenant_id, post_id).await?;";
requireOrdered(postCommandsPath, postUpdateScope, postUpdateLookup, updateAuth);
requireOrdered(
  postCommandsPath, postUpdateLookup.replace(/\s+/g, ""),
  "enforce_owned_scope(security,Resource::BlogPosts,Action::Update,post.author_id)?;",
  updateAuth.replace(/\s+/g, "").replace(/,\)/g, ")"),
);
const editorialPath = "crates/modules/rustok-blog/src/services/post/commands/editorial.rs";
const editorialCommand = (maskRustNonCode(read(editorialPath)).split("async fn run_edit_command(")[1] ?? "").replace(/\s+/g, "");
const editorialAdmission = editorialCommand.indexOf("idempotency::admit(");
const editorialAuthorization = editorialCommand.indexOf(
  "self.authorize_post_update(tenant_id,post_id,&security).await?;",
);
if (editorialAuthorization < 0 || editorialAdmission <= editorialAuthorization) {
  fail(`${editorialPath}: editing must authorize the post before admitting its receipt`);
}
requireOrdered("crates/modules/rustok-blog/src/services/post/commands.rs", "enforce_scope(&security, Resource::BlogPosts, Action::Publish)?;", "let preflight = self.find_post(tenant_id, post_id).await?");
requireOrdered("crates/modules/rustok-blog/src/services/post/commands.rs", "enforce_scope(&security, Resource::BlogPosts, Action::Delete)?;", "let preflight = self.find_post(tenant_id, post_id).await?");
requireOrdered("crates/modules/rustok-blog/src/services/post/commands.rs", "let preflight = self.find_post(tenant_id, post_id).await?;", "let txn = self.db.begin().await.map_err(BlogError::from)?;");
requireOrdered("crates/modules/rustok-blog/src/services/post/commands.rs", "let txn = self.db.begin().await.map_err(BlogError::from)?;", "Self::lock_post_in_tx(&txn, tenant_id, post_id).await?");

requireAll("crates/modules/rustok-blog/src/services/post/commands.rs", [
  "Column::Version.eq(version)",
  // One transition gate for the whole lifecycle instead of one literal call per
  // target status: the command table maps a command to the target and the gate
  // rejects an impossible transition with `BlogError::invalid_transition`.
  "ensure_transition(current, target)?",
  "fn ensure_transition(current: BlogPostStatus, next: BlogPostStatus) -> BlogResult<()>",
  "if current.can_transition_to(next) {",
  "Err(BlogError::invalid_transition(current, next))",
  "pub async fn restore_post(",
  '"Locale is required when changing localized Blog post copy or tags"',
]);
forbid("crates/modules/rustok-blog/src/services/post/commands.rs", [
  "PLATFORM_FALLBACK_LOCALE",
  'expect("localized change requires a canonical locale")',
  'expect("tag mutation requires a canonical locale")',
  'expect("localized-only update requires a canonical locale")',
]);

requireAll("crates/modules/rustok-blog/src/services/post/repository.rs", [
  "pub(super) async fn lock_post_in_tx(",
  "pub(super) async fn confirm_post_snapshot_in_tx(",
  ".filter(blog_post::Column::AuthorId.eq(post.author_id))",
  ".filter(blog_post::Column::Status.eq(post.status.clone()))",
  ".filter(blog_post::Column::Version.eq(post.version))",
]);
requireAll("crates/modules/rustok-blog/src/services/post/commands.rs", [
  "Self::lock_post_in_tx(&txn, tenant_id, post_id).await?",
  "Self::confirm_post_snapshot_in_tx(&txn, tenant_id, &post).await?",
]);
requireAll("crates/modules/rustok-blog/src/services/post/pin.rs", [
  "confirm_pin_state_in_tx(&txn, tenant_id, &post).await?",
  "fn validate_persisted_pin_state(",
  "blog_post::Column::IsPinned.eq(post.is_pinned)",
]);
const pinPath = "crates/modules/rustok-blog/src/services/post/pin.rs";
const pinCode = maskRustNonCode(read(pinPath));
for (const query of ["update", "confirm"]) {
  const branch = new RegExp(
    String.raw`if let Some\(previous_pinned_at\) = post\.pinned_at\.as_ref\(\)\s*\{\s*${query} = ${query}\.filter\(blog_post::Column::PinnedAt\.eq\(\*previous_pinned_at\)\);\s*\} else \{\s*${query} = ${query}\.filter\(blog_post::Column::PinnedAt\.is_null\(\)\);\s*\}`,
  );
  if (!branch.test(pinCode)) fail(`${pinPath}: ${query} must match the prior pin timestamp, including NULL`);
}

requireAll("crates/modules/rustok-blog/src/controllers/mod.rs", [
  "pub(super) async fn ensure_blog_module_enabled(",
  'is_tenant_module_enabled(&runtime.db_clone(), tenant_id, "blog")',
  '"MODULE_NOT_ENABLED"',
  '"The Blog operation could not be completed"',
]);
requireAll("crates/modules/rustok-blog/src/controllers/authorization.rs", [
  "pub(super) fn ensure_blog_permission(",
  "if auth.tenant_id != tenant.id",
  '"blog_tenant_mismatch"',
]);
for (const capability of ["posts", "preview_token"]) {
  requireAll(`crates/modules/rustok-blog/src/controllers/${capability}.rs`, [
    "ensure_blog_module_enabled(&runtime, tenant.id).await?;",
    "ensure_blog_permission(",
  ]);
}
forbid("crates/modules/rustok-blog/src/controllers/posts.rs", [
  "pub(super) async fn ensure_blog_module_enabled(",
]);
requireAll("crates/modules/rustok-blog/src/controllers/categories.rs", [
  "ensure_blog_module_enabled(&runtime, tenant.id).await?;",
  "ensure_category_permission(&tenant, &auth, Action::List)?;",
  "ensure_category_permission(&tenant, &auth, Action::Read)?;",
  "ensure_category_permission(&tenant, &auth, Action::Create)?;",
  "ensure_category_permission(&tenant, &auth, Action::Update)?;",
  "ensure_category_permission(&tenant, &auth, Action::Manage)?;",
  "ensure_category_permission(&tenant, &auth, Action::Delete)?;",
  "fn ensure_category_permission(",
  "if auth.tenant_id != tenant.id",
  '"blog_category_tenant_mismatch"',
]);
requireAll("crates/modules/rustok-blog/src/controllers/comments.rs", [
  "ensure_blog_module_enabled(&runtime, tenant.id).await?;",
  "ensure_blog_permission(",
]);
requireAllSource("crates/modules/rustok-blog/src/services/comment.rs", commentServiceSource, [
  "pub async fn get_comment(",
  "security: SecurityContext",
  "enforce_scope(&security, Resource::Comments, Action::Read)?;",
  /comments_read_port_context\(\s*tenant_id,\s*&security,/,
]);
requireOrdered(
  "crates/modules/rustok-blog/src/services/comment.rs",
  "enforce_scope(&security, Resource::Comments, Action::List)?;",
  "self.ensure_post_exists(tenant_id, post_id).await?;",
);

requireAll("crates/modules/rustok-blog/src/services/post/mod.rs", [
  "other => Err(BlogError::invariant(format!(",
  '"Unknown persisted Blog post status: {other}"',
]);
forbid("crates/modules/rustok-blog/src/services/post/mod.rs", [
  '"Unknown blog post status: {other}"',
]);

requireAll("crates/modules/rustok-blog/src/services/rbac.rs", [
  "Resource::BlogPosts, Action::Read",
  "Permission::BLOG_POSTS_READ",
]);
forbid("crates/modules/rustok-blog/src/services/rbac.rs", [
  "Resource::Posts, Action::Read",
  "Permission::POSTS_READ",
]);

requireAll("crates/modules/rustok-blog/src/services/category/owner.rs", [
  ".load_scoped_categories(",
  "enforce_scope(&security, Resource::BlogCategories, Action::Delete)?;",
  ".delete_module_category_with_cleanup(",
  "if !self.taxonomy_port.is_available()",
  "return Err(BlogError::TaxonomyUnavailable)",
  "ok_or(BlogError::CategoryCleanupUnavailable)?",
  '"Blog Category Taxonomy projection coverage is incomplete"',
  '"Blog Category Taxonomy projection contains duplicate identities"',
  '"Blog Category Taxonomy projection contains Category without localized copy"',
]);
requireAllSource("canonical Blog schema migration", read("crates/modules/rustok-blog/src/migrations/m20261029_000001_create_blog_schema.rs") + "\n" + readTree("crates/modules/rustok-blog/src/migrations/m20261029_000001_create_blog_schema/schema"), [
  "fk_blog_posts_tenant_category",
  "uq_blog_categories_tenant_id",
  "blog_posts_category_tenant_insert",
  "blog_posts_category_tenant_update",
  "blog_categories_delete_null_post_category",
  "ON DELETE SET NULL (category_id)",
]);
requireAll("crates/modules/rustok-blog/src/migrations/mod.rs", [
  "pub mod m20261029_000001_create_blog_schema;",
  "Box::new(m20261029_000001_create_blog_schema::Migration)",
  '"m20261029_000001_create_blog_schema"',
]);

requireAll("crates/modules/rustok-blog/src/services/category/name_projection.rs", [
  /port\s*\.load_scoped_categories\([\s\S]*?\)\s*\.await\?/,
  "BlogError::invariant(",
  // The read projection degrades a damaged Category reference instead of failing the
  // page; only the owner-invariant case (a duplicate identity) still fails closed.
  "Blog post Category Taxonomy projection contains duplicate identities",
  "reference Categories without a canonical Taxonomy projection",
]);
requireAll(categoryServicePath, [
  /self\.taxonomy_port\s*\.lock_category_hierarchy_writer_in_tx\(&txn, tenant_id\)\s*\.await\?/,
  "ensure_hierarchy_coverage_in_tx(&*self.taxonomy_port, &txn, tenant_id).await?",
  ".load_scoped_categories((&txn).into(), tenant_id, Some(&category_ids), &locale, None)",
  "port.reorder_category_siblings_in_tx(txn, tenant_id, parent_id, &ordered_sibling_ids)",
  "placement.parent_id",
  "self.publish_blog_reindex_in_tx(&txn, tenant_id, security.user_id)",
  "Blog category {category_id} is missing canonical Taxonomy ownership or hierarchy",
  "Blog category {category_id} has no canonical localized copy",
  "Blog category Taxonomy hierarchy coverage is incomplete before create",
  "Blog category Taxonomy projection contains Category without localized copy before create",
]);
requireOrdered(categoryServicePath, categoryHierarchyLock, "ensure_hierarchy_coverage_in_tx(&*self.taxonomy_port");
requireOrdered(categoryServicePath, categoryHierarchyLock, ".load_scoped_categories(", categoryUpdateSource);
requireOrdered(categoryServicePath, ".load_scoped_categories(", "if canonical.len() != 1", categoryUpdateSource);

requireAll(categoryMovePath, [
  /self\.taxonomy_port\s*\.lock_category_hierarchy_writer_in_tx\(&txn, tenant_id\)\s*\.await\?/,
  /\.load_scoped_categories\(\s*\(&txn\)\.into\(\),\s*tenant_id,\s*Some\(&category_ids\),/,
  ".move_category_in_tx(",
  '"Blog category {category_id} has no canonical Taxonomy hierarchy placement during move"',
  '"Blog category Taxonomy ownership coverage is incomplete during move"',
  "usize::try_from(input.position)",
  ".map_err(storage_category_tree_error)?",
  'BlogError::invariant("Moved category placement was not persisted")',
  '"Blog category Taxonomy hierarchy coverage is incomplete"',
  "Persisted Blog category depth is missing",
]);
requireOrdered(categoryMovePath, categoryHierarchyLock, "load_categories_in_tx(&txn, tenant_id)");
forbid(categoryMovePath, [
  "or_insert((None, 0))",
  "taxonomy_category_hierarchy::",
  "taxonomy_term::Entity::find(",
  "taxonomy_term::Column::",
  "entities::{taxonomy_category_hierarchy, taxonomy_term}",
  "TaxonomyTermKind::Category",
]);
requireAll(categoryDeletePath, [
  /self\.taxonomy_port\s*\.lock_category_hierarchy_writer_in_tx\(txn, tenant_id\)\s*\.await\?/,
  ".delete_category_placement_and_compact_in_tx(txn, tenant_id, self.blog_category_id)",
  "BlogError::category_not_found(self.blog_category_id)",
  "detach_category_from_posts_in_tx",
  "blog_post::Column::CategoryId.eq(category_id)",
  "blog_post::Column::Version.gt(0)",
  "blog_post::Column::Version.ne(i32::MAX)",
  "sea_orm::sea_query::Expr::col(blog_post::Column::Version).add(1)",
  '"Blog category {category_id} cannot be detached from {remaining} post(s) because their persisted version is invalid or exhausted"',
]);
requireOrdered(categoryDeletePath, ".lock_category_hierarchy_writer_in_tx(", ".delete_category_placement_and_compact_in_tx(");
requireOrdered(categoryDeletePath, ".delete_category_placement_and_compact_in_tx(", "detach_category_from_posts_in_tx(txn");
forbid(categoryDeletePath, [
  "taxonomy_category_hierarchy::",
  "taxonomy_term::",
  "TaxonomyScopeType::Module",
  "TaxonomyTermKind::Category",
]);

for (const path of [
  categoryServicePath,
  categoryMovePath,
  categoryDeletePath,
  "crates/modules/rustok-blog/src/services/category/owner.rs",
  "crates/modules/rustok-blog/src/services/category/name_projection.rs",
  "crates/modules/rustok-blog/src/services/category/taxonomy_sync.rs",
  "crates/modules/rustok-blog/src/error/mod.rs",
]) {
  if (/\brustok_taxonomy\b|\btaxonomy_(?:term|category_hierarchy)\s*::/.test(maskRustNonCode(read(path)))) {
    fail(`${path}: Blog must use its Taxonomy port instead of Taxonomy implementation or entities`);
  }
}
if (/\brustok_taxonomy\b|\btaxonomy_term\s*::/.test(maskRustNonCode(tagServiceSource))) {
  fail("Blog tag services must use the Blog Taxonomy port instead of Taxonomy implementation or entities");
}

requireAll("crates/modules/rustok-blog/src/services/post/repository.rs", [
  `load_channel_slugs(
        &self,
        tenant_id: Uuid`,
  `load_channel_slugs_map(
        &self,
        tenant_id: Uuid`,
  "validate_persisted_version",
  "next_persisted_version",
  '"invalid persisted version"',
  '"Title is required for a new locale"',
  '"Content is required for a new locale"',
]);
requireAll("crates/modules/rustok-blog/src/services/post/queries.rs", [
  "mod public_feed;",
  "if let Err(error) = Self::validate_persisted_version(&post)",
]);
requireAll("crates/modules/rustok-blog/src/services/post/queries/public_feed.rs", [
  "pub async fn list_public_visible_keyset(",
]);
forbid("crates/modules/rustok-blog/src/services/post/repository.rs", [
  "translation_seed_in_tx",
  "baseline.as_ref()",
]);

requireAllSource("crates/modules/rustok-blog/src/services/tag.rs", tagServiceSource, [
  ".load_tags_by_ids(",
  ".lock_tag_in_tx(&txn, tenant_id, tag_id)",
  ".update_tag_in_tx(",
  ".delete_tag_in_tx(&txn, tenant_id, tag_id, &security)",
  "BLOG_SCOPE_VALUE",
  "bump_posts_for_tag_relation_removal_in_tx",
  "blog_post::Column::Version.gt(0)",
  "blog_post::Column::Version.ne(i32::MAX)",
  "Expr::col(blog_post::Column::Version).add(1)",
  "updated.rows_affected as u64 != valid_relation_count",
  "blog_post_tag::Column::TenantId.eq(tenant_id)",
  "blog_post_tag::Column::PostId.eq(post_id)",
  "blog_post_tag::Column::TagId.eq(tag_id)",
  "tenant_id: Set(tenant_id)",
  /\.ensure_module_tags_in_tx\(\s*txn,\s*tenant_id,\s*&normalized_locale,\s*&normalized_names,\s*allow_create,\s*\)\s*\.await\?/,
  "validate_post_tag_terms_in_tx(port, txn, tenant_id, &term_ids, &normalized_locale).await?",
]);
requireAll("crates/modules/rustok-blog/src/domain/richtext.rs", [
  'BlogError::invariant("Stored article content is not a document")',
  "Stored article content violates the Article richtext contract",
  "Stored article content cannot be projected as Article richtext",
  "Stored article content cannot produce Article plain text",
]);
forbid("crates/modules/rustok-blog/src/domain/richtext.rs", [
  'map_err(|_| BlogError::validation("Stored article content is not a document"))',
]);

requireAll("crates/libs/rustok-core/src/error/mod.rs", [
  '#[error("Internal error: {0}")]' ,
  "Internal(String)",
  "Error::Internal(_) => ErrorKind::Internal",
]);
requireAll("crates/libs/rustok-core/src/registry.rs", [
  "crate::Error::Internal(format!(",
  "module `{}` runtime extension registration failed: {error}",
]);
requireAll("crates/modules/rustok-blog/src/module.rs", [
  "fn dependencies(&self)",
  '["content", "taxonomy", "events", "channel"]',
]);
requireAll("crates/modules/rustok-blog/rustok-module.toml", [
  'content = { version_req = ">=0.1.0" }',
  'events = { version_req = ">=0.1.0" }',
  'taxonomy = { version_req = ">=0.1.0" }',
  'channel = { version_req = ">=0.1.0" }',
]);
requireAll("crates/modules/rustok-blog/src/module.rs", [
  "Resource::Tags",
  "Action::Create",
  "Action::Read",
  "Action::Update",
  "Action::Delete",
  "Action::List",
  "Action::Manage",
]);
requireAll("crates/modules/rustok-blog/src/module.rs", [
  'fn slug(&self) ->',
  '"blog"',
  'fn name(&self) ->',
  '"Blog"',
  'fn description(&self) ->',
  '"Posts, Categories, Tags, and optional Comments integration"',
  "Permission::BLOG_POSTS_CREATE",
  "Permission::BLOG_POSTS_READ",
  "Permission::BLOG_POSTS_UPDATE",
  "Permission::BLOG_POSTS_DELETE",
  "Permission::BLOG_POSTS_LIST",
  "Permission::BLOG_POSTS_PUBLISH",
  "Permission::BLOG_POSTS_MANAGE",
  "Permission::BLOG_CATEGORIES_CREATE",
  "Permission::BLOG_CATEGORIES_READ",
  "Permission::BLOG_CATEGORIES_UPDATE",
  "Permission::BLOG_CATEGORIES_DELETE",
  "Permission::BLOG_CATEGORIES_LIST",
  "Permission::BLOG_CATEGORIES_MANAGE",
]);

requireAll("crates/modules/rustok-blog/rustok-module.toml", [
  'slug = "blog"',
  'name = "Blog"',
  'query = "graphql::BlogQuery"',
  'mutation = "graphql::BlogMutation"',
  'runtime_data_factory = "graphql::attach_schema_data"',
  'axum_router = "controllers::axum_router"',
  'leptos_crate = "rustok-blog-admin"',
  'next_package = "@rustok/blog-admin"',
  'leptos_crate = "rustok-blog-storefront"',
  'next_package = "@rustok/blog-frontend"',
  'profile = "blog_post_comments"',
  'provider_contracts = ["comments.thread"]',
]);

forbid("crates/modules/rustok-blog/src/services/category/commands/copy.rs", [
  "blog-category-tree:",
]);
requireAll("crates/modules/rustok-blog/src/services/category/taxonomy_sync.rs", [
  "port: &dyn BlogTaxonomyPort",
  "port.load_category_locale_copy_in_tx(txn, tenant_id, category_id, locale)",
  /port\.sync_category_copy_in_tx\(\s*txn,\s*tenant_id,\s*BlogTaxonomySyncCategoryInput/,
]);
forbid("crates/modules/rustok-blog/src/services/category/taxonomy_sync.rs", [
  "map_taxonomy_error",
  "BlogError::Validation(format!(",
]);

requireAllSource("canonical Blog schema migration", read("crates/modules/rustok-blog/src/migrations/m20261029_000001_create_blog_schema.rs") + "\n" + readTree("crates/modules/rustok-blog/src/migrations/m20261029_000001_create_blog_schema/schema"), [
  "fk_blog_post_channel_visibility_tenant_post",
  "blog_post_channel_visibility_tenant_insert",
  "blog_post_channel_visibility_tenant_update",
]);

requireAll("crates/modules/rustok-blog/src/services/comment_projection.rs", [
  "fn authoritative_comment_count(total: u64) -> Result<i32, Error>",
  "const MAX_COMMENT_PROJECTION_ATTEMPTS: usize = 5",
  "let Some(change) = comment_projection_change(&envelope.event) else",
  "delivery.tenant_id != envelope.tenant_id",
  "delivery.post_id != change.post_id",
  "delivery.comment_id != change.comment_id",
  ".list_public_comments_for_target(",
  ".lock_exclusive()",
  "current_revision != observed_revision",
  "txn.rollback().await?;",
  "post.comment_count < 0",
  ".checked_sub(post.comment_count)",
  "persist_comment_projection_in_tx(&txn, &post, authoritative_count)",
  "let post_updated = applied_delta != 0;",
  "Column::CommentCount",
  "projection_revision: Set(next_projection_revision)",
  "blog_comment_projection_delivery::Entity::insert(",
  "if post_updated",
  "DomainEvent::ReindexRequested",
  ".publish_in_tx(",
  "txn.commit().await?",
]);
const commentProjectionPath = "crates/modules/rustok-blog/src/services/comment_projection.rs";
const projectionWrite = blogProductionCode(read(commentProjectionPath))
  .split("async fn persist_comment_projection_in_tx(")[1] ?? "";
if (!hasBlogProjectionRevisionIncrement(projectionWrite) || !hasBlogProjectionRevisionWrite(projectionWrite)) {
  fail(`${commentProjectionPath}: the write fence must increment and persist the projection revision`);
}
requireAllSource(commentProjectionPath, projectionWrite, [
  ".filter(blog_post::Column::CommentProjectionRevision.eq(post.comment_projection_revision))",
  "result.rows_affected == 1",
]);
forbid("crates/modules/rustok-blog/src/services/comment_projection.rs", [
  "delivery.event_id >= envelope.id",
  "order_by_desc(blog_comment_projection_delivery::Column::EventId)",
  "fn next_comment_count(",
  "projection_applied_delta",
  "delta: Set(i32::from(counted))",
]);
forbid("crates/modules/rustok-blog/src/services/comment_projection.rs", [
  "blog_post::Column::Version",
  "blog_post::Column::UpdatedAt",
  "DomainEvent::BlogPostUpdated {\n                    post_id: change.post_id",
]);

requireAll("scripts/verify/verify-blog-comments-event-projection.mjs", [
  "authoritative_comment_count",
  "const MAX_COMMENT_PROJECTION_ATTEMPTS: usize = 5",
  "current_revision != observed_revision",
  "out_of_order_events_converge_to_authoritative_owner_state",
  "stale_owner_read_retries_after_a_newer_projection_commits",
  "one_time_persisted_comment_count_reconciliation_pending",
]);

requireAll("scripts/verify/verify-blog-comments-event-projection.test.mjs", [
  "rejects a projection that stops reading the Comments owner total",
  "rejects removal of the post row lock and optimistic revision fence",
  "rejects reintroduction of event-id causal ordering",
  "rejects a projection that stops publishing the neutral reindex event",
  "rejects removal of the persisted per-post projection revision",
  "rejects a stale projection case matrix",
]);
forbid("scripts/verify/verify-blog-comments-event-projection.test.mjs", [
  "missingRetryLimitCase",
  "missingRetryDecisionHelper",
  "missingRetryPolicyHarness",
  "optimistic_retry_limit_rolls_back_and_replays_after_conflict_clears",
  "ProjectionUpdateDecision",
]);

requireAll("crates/modules/rustok-blog/src/graphql/query.rs", [
  "mod visibility;",
  "Err(BlogError::Forbidden(_)) if is_public_request(ctx) => Ok(None)",
  "query_tenant_id(ctx, tenant, tenant_id)?",
  '"Blog is not available for the current channel"',
]);
requireAll("crates/modules/rustok-blog/src/graphql/query/visibility.rs", [
  '"Blog queries must use the current tenant"',
]);
requireAll("crates/modules/rustok-blog/src/graphql/mutation.rs", [
  "mutation_tenant_id(tenant, &auth, tenant_id)?",
  '"Blog mutations must use the current tenant"',
]);
// A marker in another resolver cannot protect a mutation that bypassed tenant
// admission. Check each rustfmt-shaped Object method as a source guard; actual
// transport tests still own behavioral authority and error semantics.
const mutationPath = "crates/modules/rustok-blog/src/graphql/mutation.rs";
const mutationMethods = [...read(mutationPath).matchAll(
  /^ {4}async fn\s+(\w+)\b([\s\S]*?)(?=^ {4}async fn\s+|^\})/gm,
)];
if (mutationMethods.length === 0) fail(`${mutationPath}: expected GraphQL mutation methods`);
for (const method of mutationMethods) {
  if (!method[2].includes("mutation_tenant_id(tenant, &auth, tenant_id)?")) {
    fail(`${mutationPath}: mutation ${method[1]} must resolve current tenant authority`);
  }
}

for (const path of rustFiles("crates/modules/rustok-blog/src/graphql")) {
  forbid(path, [
    "async_graphql::Error::new(err.to_string())",
    "async_graphql::Error::new(error.to_string())",
    "format!(\"Channel module check failed: {error}\")",
    "resolved via ",
    "request_channel_resolution_source(",
  ]);
}
for (const path of rustFiles("crates/modules/rustok-blog/src/integrations")) {
  // Fixtures may seed the owner's entities; every production item, including
  // items after an inline test module, must still use the owner service.
  forbidSource(path, blogProductionCode(read(path)), ["crate::entities", "crate::{entities", "crate::entities::"]);
}

requireAll("crates/modules/rustok-blog/src/module.rs", [
  "register_seo_target_provider(extensions, seo_targets::BlogSeoTargetProvider)",
  "register_reaction_subject_provider_factory(",
  "reaction_subject::BlogReactionSubjectProviderFactory,",
],);
if (!hasBlogProjectionRegistration(read("crates/modules/rustok-blog/src/module.rs"))) {
  fail("crates/modules/rustok-blog/src/module.rs: register_event_listeners must inject the host-selected Events bus and optional CommentsThreadPort into the Blog projection handler");
}
requireAll("crates/modules/rustok-blog/src/module.rs", [
  "rustok_core::Error::Internal(format!(",
  "blog SEO target registration failed: {error}",
  "blog reaction subject factory registration failed: {error}",
]);
forbid("crates/modules/rustok-blog/src/module.rs", [
  "rustok_core::Error::Validation(format!(\n                    \"blog SEO target registration failed: {error}\"",
  "rustok_core::Error::Validation(format!(\n                \"blog reaction subject factory registration failed: {error}\"",
]);

requireAll("crates/modules/rustok-blog/src/integrations/seo_targets.rs", [
  /let mut service = PostService::new\(runtime\.db\.clone\(\), runtime\.event_bus\.clone\(\)\);/,
  /service\s*\.get_post_with_locale_fallback_on_channel\(/,
  /service\s*\.get_post_by_slug_on_channel\(/,
  "fn optional_post(result: crate::BlogResult<PostResponse>) -> AnyResult<Option<PostResponse>>",
  "Err(BlogError::PostNotFound(_)) => Ok(None)",
]);

requireAll("crates/modules/rustok-blog/src/integrations/reaction_subject.rs", [
  "load_post_subject_snapshot(&self.db, subject.tenant_id(), subject.subject_id())",
  "is_post_visible_for_channel(&snapshot.channel_slugs, context.channel.as_deref())",
  "let current_revision = blog_post_revision(snapshot.version)?;",
]);

requireAll("crates/modules/rustok-blog/src/error/mod.rs", [
  "ChannelWriteReferenceError::InvalidReference(message) => Self::Validation(message)",
  "ChannelWriteReferenceError::RetryTransaction(message) => Self::from(",
  'rustok_api::PortError::conflict("blog.channel_write_retry", message)',
  "ChannelWriteReferenceError::Storage(error) => Self::Database(error)",
]);

requireAll("crates/modules/rustok-blog/src/integrations/public_comments_snapshot.rs", [
  "fn snapshot_key(identity: &PublicCommentsSnapshotIdentity) -> Option<String>",
  "Blog public comments snapshot identity serialization failed",
  "let Some(key) = snapshot_key(identity) else",
]);
forbid("crates/modules/rustok-blog/src/integrations/public_comments_snapshot.rs", [
  "serde_json::to_vec(identity).unwrap_or_default()",
]);

requireAll("crates/modules/rustok-blog/src/controllers/comments.rs", [
  "ensure_blog_permission(\n        &tenant,\n        &auth,",
]);

requireAll("crates/modules/rustok-blog/src/integrations/seo_targets.rs", [
  "Err(BlogError::PostNotFound(_)) => Ok(None)",
  "Err(error) => Err(SeoTargetError::provider(error))",
]);
forbid("crates/modules/rustok-blog/src/integrations/seo_targets.rs", [
  'anyhow::anyhow!("Blog SEO owner read failed: {error}")',
]);

requireAll("crates/modules/rustok-blog/src/error/public.rs", [
  "pub struct BlogPublicError",
  "ErrorKind::Database | ErrorKind::Internal",
  '"The Blog operation could not be completed"',
]);

requireAll("crates/modules/rustok-blog/src/error/public.rs", [
  "pub fn internal() -> Self",
  "StatusCode::INTERNAL_SERVER_ERROR.as_u16()",
]);
requireAll("crates/modules/rustok-blog/src/error/mod.rs", [
  "TaxonomyTermNotFound(Uuid)",
  /BlogError::TaxonomyTermNotFound\(id\)\s*=>\s*RichError::new\(\s*ErrorKind::NotFound,/,
  '.with_error_code("TAXONOMY_TERM_NOT_FOUND")',
  "BlogError::Conflict(message) => RichError::new(ErrorKind::Conflict, message)",
]);
requireAll("crates/modules/rustok-taxonomy/src/error.rs", [
  '#[error("Taxonomy internal operation failed")]',
  "Internal(String)",
  "pub fn internal(message: impl Into<String>) -> Self",
]);
requireAll("crates/modules/rustok-blog/src/dto/comment.rs", [
  "pub command_id: Uuid",
  "Stable identity of this logical create command. Reuse across retries.",
]);
requireAllSource("crates/modules/rustok-blog/src/services/comment.rs", commentServiceSource, [
  "input.command_id",
  ".with_idempotency_key(",
  "Self::ensure_blog_target(&existing)?;",
  "comments_read_port_context(",
]);
requireOrdered(
  "crates/modules/rustok-blog/src/services/comment/commands.rs",
  "enforce_scope(&security, Resource::Comments, Action::Create)?;",
  "self.ensure_post_exists(tenant_id, post_id).await?;",
);
requireOrdered(
  "crates/modules/rustok-blog/src/services/comment/commands.rs",
  "enforce_scope(&security, Resource::Comments, Action::Update)?;",
  "let existing = call_comments_port("
);
requireOrdered(
  "crates/modules/rustok-blog/src/services/comment/commands.rs",
  "enforce_scope(&security, Resource::Comments, Action::Delete)?;",
  "let existing = call_comments_port("
);

const adminModelPath = "crates/modules/rustok-blog/admin/src/model.rs";
const adminUpdate = read(adminModelPath).match(/^pub struct BlogPostUpdate\s*\{([\s\S]*?)^\}/m);
if (!adminUpdate) fail(`${adminModelPath}: expected the typed BlogPostUpdate command`);
else {
  // Check the update command itself: create-form and response revisions do not
  // establish that a serialized edit requires its loaded predecessor revision.
  requireAllSource(adminModelPath, adminUpdate[1], [
    "pub version: i32",
    "pub excerpt: Patch<String>",
    "pub category_id: Patch<String>",
    "pub seo_title: Patch<String>",
    "pub seo_description: Patch<String>",
  ]);
  forbidSource(adminModelPath, adminUpdate[1], ["pub version: Option<i32>"]);
}
requireAll("crates/modules/rustok-blog/admin/src/core/commands.rs", [
  "pub fn build_post_update(",
  "let baseline = BlogPostEditorFormState::from_post(post)",
  "let own_copy = post.requested_locale == post.effective_locale;",
  "post.id == post_id",
  "Some(post.version) == draft.version",
  "post.requested_locale == draft.locale",
  "version: post.version",
]);
requireAll("crates/modules/rustok-blog/admin/src/transport/graphql_adapter.rs", [
  "input: BlogPostUpdate",
]);
requireAll("crates/modules/rustok-blog/admin/src/transport/native_server_adapter.rs", [
  "update: BlogPostUpdate",
  "version: update.version",
  "fn public_internal_error() -> ServerFnError",
  "Err(error) => Err(public_blog_error(error))",
  "use_context::<HostRuntimeContext>().ok_or_else(public_internal_error)?",
]);
for (const path of [
  "crates/modules/rustok-blog/admin/src/transport/native_server_adapter.rs",
  "crates/modules/rustok-blog/admin/src/transport/native_server_adapter/widget.rs",
  "crates/modules/rustok-blog/admin/src/transport/native_server_adapter/categories.rs",
]) {
  const serverFunctions = [...read(path).matchAll(/#\[server\(([\s\S]*?)\)\]/g)];
  if (serverFunctions.length === 0) fail(`${path}: expected native server functions`);
  for (const [, attributes] of serverFunctions) {
    if (!/\binput\s*=\s*leptos::server_fn::codec::Json\b/.test(attributes)) {
      fail(`${path}: native admin inputs must preserve JSON null, number and string types`);
    }
    if (!/\bclient\s*=\s*rustok_auth_ui::ui::leptos::AuthorizedBrowserClient\b/.test(attributes)) {
      fail(`${path}: native admin browser calls must use canonical auth metadata`);
    }
  }
}
requireAll("crates/modules/rustok-blog/storefront/src/transport/native_server_adapter.rs", [
  "fn public_internal_error() -> ServerFnError",
  "use_context::<HostRuntimeContext>().ok_or_else(public_internal_error)?",
  '"Blog is not available for the current channel"',
  "context.tenant_id != tenant_id",
]);
for (const path of [
  "crates/modules/rustok-blog/admin/src/transport/native_server_adapter.rs",
  "crates/modules/rustok-blog/storefront/src/transport/native_server_adapter.rs",
]) {
  forbid(path, [
    "expect_context::<HostRuntimeContext>()",
    ".map_err(ServerFnError::new)?",
    "TransactionalEventBus in host runtime context",
    "Err(error) => Err(ServerFnError::new(error))",
  ]);
}

forbid("crates/modules/rustok-blog/src/lib.rs", [
  "pub mod entities;",
  "pub use entities::",
  "pub use self::entities",
  "pub use crate::entities",
  " blog_category,",
  " blog_post,",
  " blog_post_tag,",
  " blog_post_translation,",
  "blog_category::",
  "blog_post::",
  "blog_post_tag::",
  "blog_post_translation::",
]);

// `src/ports/mod.rs` exposes typed owner in-transaction orchestration commands; persistence
// entities are strictly private.
requireAll("crates/modules/rustok-blog/src/ports/mod.rs", [
  "pub use crate::services::orchestration::*;",
]);
forbid("crates/modules/rustok-blog/src/ports/mod.rs", [
  "pub use crate::entities",
  "pub mod entities",
  " blog_category,",
  " blog_post,",
  " blog_post_tag,",
  " blog_post_translation,",
  "blog_category::",
  "blog_post::",
  "blog_post_tag::",
  "blog_post_translation::",
  "blog_comment_projection_delivery",
  "blog_post_channel_visibility",
  "blog_post_route",
  "blog_preview_token",
  "blog_tag_usage",
]);

// SQLite (the unit-test backend of `rustok-test-utils`) rejects
// `ALTER TABLE ... ADD CONSTRAINT`, so a Blog migration may only add a foreign key through a
// guarded `create_foreign_key`; a table that is created in the same migration declares its
// foreign keys inside `CREATE TABLE` instead.
for (const path of rustFiles("crates/modules/rustok-blog/src/migrations")) {
  const lines = read(path).split("\n");
  lines.forEach((line, index) => {
    if (!line.includes(".create_foreign_key(")) return;
    const window = lines.slice(Math.max(0, index - 20), index).join("\n");
    if (!window.includes("DatabaseBackend::")) {
      fail(
        `${path}:${index + 1}: create_foreign_key must be guarded by a DatabaseBackend check (SQLite rejects ALTER TABLE ADD CONSTRAINT)`,
      );
    }
  });
}

// A re-export that names a symbol the target module does not expose is a compile error only
// `rustc` reports, so the Blog module surface is resolved here instead: every name re-exported
// out of `src/services/mod.rs` must be declared in the module it names or re-exported from one
// of that module's own children. Without this rule `pub(crate) use post::BLOG_POST_TARGET_TYPE;`
// passed every source guard while the crate no longer compiled.
const blogServicesIndex = "crates/modules/rustok-blog/src/services/mod.rs";
function blogModuleFile(moduleName) {
  for (const candidate of [
    `crates/modules/rustok-blog/src/services/${moduleName}/mod.rs`,
    `crates/modules/rustok-blog/src/services/${moduleName}.rs`,
  ]) {
    if (existsSync(join(repoRoot, candidate))) return candidate;
  }
  return undefined;
}
function reexportedNames(source) {
  const names = new Set();
  for (const statement of source.matchAll(
    /pub(?:\(crate\))?\s+use\s+[^;{]*::\s*\{([^}]*)\}/gs,
  )) {
    for (const part of statement[1].split(",")) {
      const name = part.trim().split(/\s+as\s+/).pop().trim();
      if (name && name !== "self" && name !== "*") names.add(name);
    }
  }
  for (const statement of source.matchAll(
    /pub(?:\(crate\))?\s+use\s+[^;{]*::\s*([A-Za-z_][A-Za-z0-9_]*)\s*;/g,
  )) {
    names.add(statement[1]);
  }
  return names;
}
const blogServicesSource = read(blogServicesIndex);
const blogServiceReexports = [
  ...blogServicesSource.matchAll(
    /pub(?:\(crate\))?\s+use\s+([A-Za-z_][A-Za-z0-9_]*)\s*::\s*([A-Za-z_][A-Za-z0-9_]*)\s*;/g,
  ),
].map((statement) => [statement[1], statement[2]]);
for (const statement of blogServicesSource.matchAll(
  /pub(?:\(crate\))?\s+use\s+([A-Za-z_][A-Za-z0-9_]*)\s*::\s*\{([^}]*)\}/gs,
)) {
  if (["crate", "super", "self"].includes(statement[1])) continue;
  const target = blogModuleFile(statement[1]);
  if (!target) {
    fail(`${blogServicesIndex}: re-export names unknown Blog module '${statement[1]}'`);
    continue;
  }
  const targetSource = read(target);
  const exposed = reexportedNames(targetSource);
  for (const part of statement[2].split(",")) {
    const name = part.trim().split(/\s+as\s+/)[0].trim();
    if (!name || name === "self" || name === "*") continue;
    const declared = new RegExp(
      `^\\s*(?:pub(?:\\([^)]*\\))?\\s+)?(?:async\\s+|unsafe\\s+)?(?:fn|const|static|struct|enum|trait|type|mod)\\s+${name}\\b`,
      "m",
    ).test(targetSource);
    if (!declared && !exposed.has(name)) {
      fail(
        `${blogServicesIndex}: re-export '${name}' from '${statement[1]}' is not exposed by ${target} (rustc reports an unresolved or private import)`,
      );
    }
  }
}
for (const [moduleName, name] of blogServiceReexports) {
  if (moduleName === "crate" || moduleName === "super" || moduleName === "self") continue;
  const target = blogModuleFile(moduleName);
  if (!target) {
    fail(`${blogServicesIndex}: re-export names unknown Blog module '${moduleName}'`);
    continue;
  }
  const targetSource = read(target);
  const declared = new RegExp(
    `^\\s*(?:pub(?:\\([^)]*\\))?\\s+)?(?:async\\s+|unsafe\\s+)?(?:fn|const|static|struct|enum|trait|type|mod)\\s+${name}\\b`,
    "m",
  ).test(targetSource);
  if (!declared && !reexportedNames(targetSource).has(name)) {
    fail(
      `${blogServicesIndex}: re-export '${name}' from '${moduleName}' is not exposed by ${target} (rustc reports an unresolved or private import)`,
    );
  }
}

forbid("crates/modules/rustok-blog/src/services/category/commands/placement.rs", [
  "blog-category-tree:",
]);
forbid("crates/modules/rustok-blog/src/services/category/commands/delete.rs", [
  "blog-category-tree:",
]);

requireAll("crates/modules/rustok-taxonomy/src/category_hierarchy.rs", [
  "pub async fn lock_category_hierarchy_writer_in_tx(",
  "pg_advisory_xact_lock(hashtextextended($1, 0))",
]);

requireAll("crates/modules/rustok-taxonomy/src/owner_category_read.rs", [
  "Taxonomy Category hierarchy contains a missing or foreign-scope parent",
  "Taxonomy Category hierarchy contains an invalid position or self-parent",
]);
requireAll("crates/modules/rustok-taxonomy/src/module_term_mutation.rs", [
  ".filter(taxonomy_term::Column::ScopeValue.eq(module_scope))",
  ".lock_exclusive()",
]);
requireAll("crates/modules/rustok-taxonomy/src/services.rs", [
  '"Module-owned Taxonomy terms must be updated by their owning module"',
  '"Module-owned Taxonomy terms must be deleted by their owning module"',
  ".lock_exclusive()",
]);
requireAll("crates/modules/rustok-taxonomy/src/services.rs", [
  "let Some(term) = taxonomy_term::Entity::find_by_id(route.term_id)",
  ".lock_exclusive()",
  "let Some(term) = taxonomy_term::Entity::find()",
]);
const channelServicePath = "crates/modules/rustok-channel/src/services/channel_service.rs";
const channelServiceCode = maskRustNonCode(read(channelServicePath));
forbid(channelServicePath, ["pub async fn is_module_enabled(", "pub async fn is_module_enabled_for_tenant(", "channel_module_binding::Entity"]);
requireAll("crates/modules/rustok-channel/src/ports.rs", [
  "impl ActiveChannelSelectionPort for crate::ChannelService",
  "rustok_channel_embedded::resolve_active_selection(&self.db, context, selector)",
]);
requireAll("crates/modules/rustok-channel/embedded/src/lib.rs", [
  "POSTGRES_ACTIVE_CHANNEL_SELECTORS",
  "WHERE tenant_id = $1 AND {predicate} = $2 LIMIT 2",
  "FROM channels WHERE is_active = TRUE",
  "WHERE tenant_id = ? AND {predicate} = ? LIMIT 2",
  "Statement::from_sql_and_values(backend, sql, [tenant_id.into(), value])",
]);
requireAll("crates/modules/rustok-channel/ports/src/postgres_projection.rs", [
  "pub const POSTGRES_ACTIVE_CHANNEL_SELECTORS",
  "WHERE is_active",
  "pg_catalog.current_schema()",
]);
requireAll("crates/modules/rustok-blog/src/graphql/query.rs", [
  ".for_request(tenant_id, request_context)",
]);
requireAll("crates/modules/rustok-blog/storefront/src/transport/native_server_adapter.rs", [
  ".for_request(tenant_id, request_context)",
  "request_context",
  ".is_some_and(|context| context.tenant_id != tenant_id)",
]);
requireAll("crates/modules/rustok-blog/admin/src/transport/native_server_adapter.rs", [
  "is_tenant_module_enabled(runtime.db(), tenant.id, \"blog\")",
  'Ok(false) => return Err(ServerFnError::new("Blog module is not enabled"))',
  "Err(_) => return Err(public_internal_error())",
]);
requireAll("crates/modules/rustok-comments/src/services.rs", [
  "Comment position is exhausted for thread",
  "active.comment_count = Set(thread.comment_count)",
  ".lock_exclusive()",
]);
requireAll("crates/modules/rustok-comments/src/entities/comment_thread.rs", [
  "self.last_commented_at = Set(latest.map(|comment| comment.created_at))",
]);
requireAll("crates/modules/rustok-blog/src/dto/post.rs", [
  "pub next_cursor: Option<String>,",
  "pub struct AdminPostCursor",
  "pub fn decode(",
]);
requireAll("crates/modules/rustok-blog/src/error/public.rs", [
  "let internal = matches!(rich.kind, ErrorKind::Database | ErrorKind::Internal)",
  "ErrorKind::Internal.error_code().to_string()",
  "The Blog operation could not be completed",
]);

requireAll("crates/modules/rustok-taxonomy/src/owner_category_hierarchy_mutation.rs", [
  "pub async fn reorder_module_category_siblings_in_tx(",
  "Module Category sibling order must match the canonical sibling set exactly",
  "pub async fn delete_module_category_placement_and_compact_in_tx(",
  "Category must be a leaf before deletion; move or delete its children first",
  "Module Category hierarchy coverage is incomplete during deletion",
]);
requireAll("crates/modules/rustok-taxonomy/src/owner_category_route_sync.rs", [
  "crate::lock_category_hierarchy_writer_in_tx(txn, tenant_id).await?",
]);
forbid("crates/modules/rustok-taxonomy/src/owner_category_route_sync.rs", [
  "serialize_category_hierarchy_writer",
]);

requireAll("crates/modules/rustok-taxonomy/src/owner_category_sync.rs", [
  "lock_category_hierarchy_writer_in_tx(txn, tenant_id).await?",
]);
forbid("crates/modules/rustok-taxonomy/src/owner_category_sync.rs", [
  "serialize_category_hierarchy_writer",
]);

const taxonomyDeletePath = "crates/modules/rustok-taxonomy/src/category_delete.rs";
const taxonomyDeleteCode = maskRustNonCode(read(taxonomyDeletePath));
const taxonomyDeleteInTx = taxonomyDeleteCode.split("async fn delete_category_in_tx<")[1] ?? "";
requireOrdered(
  taxonomyDeletePath, "crate::lock_category_hierarchy_writer_in_tx(txn, tenant_id).await?",
  ".lock_exclusive()", taxonomyDeleteInTx,
);
requireOrdered(
  taxonomyDeletePath, ".filter(taxonomy_term::Column::TenantId.eq(tenant_id))",
  ".one(txn)", taxonomyDeleteInTx,
);

requireAll("crates/modules/rustok-blog/src/graphql/mutation.rs", [
  "let tenant_id = mutation_tenant_id(tenant, &auth, tenant_id)?;",
  "ensure_authenticated_blog_channel_enabled(",
  '"Permission denied: comments:create required"',
]);

requireAll("crates/modules/rustok-taxonomy/src/owner_read.rs", [
  "pub async fn load_term_names_strict_for_module(",
  "Taxonomy owner attachment references a term outside the allowed module/global scope",
  "TaxonomyScopeType::Global",
  "TaxonomyScopeType::Module",
]);

requireAllSource("crates/modules/rustok-blog/src/services/tag.rs", tagServiceSource, [
  "enforce_scope(&security, Resource::Tags, Action::Create)?;",
  ".create_tag_in_tx(",
  "publish_tag_post_refreshes_in_tx(&self.events, &txn, tenant_id, tag_id, security.user_id)",
]);
forbidSource("crates/modules/rustok-blog/src/services/tag.rs", tagServiceSource, [
  "CreateTaxonomyTermInput",
  ".create_term(",
]);

const postCreatePath = "crates/modules/rustok-blog/src/services/post/commands/create.rs";
const postCreate = (maskRustNonCode(read(postCreatePath)).split("pub async fn create_post(")[1] ?? "")
  .split("async fn run_creation(")[0];
const publishAdmission = /if input\.publish\s*\|\|\s*input\.scheduled_at\.is_some\(\)\s*\{\s*enforce_owned_scope\(&security, Resource::BlogPosts, Action::Publish, author\)\?;\s*\}/;
const publishAdmissionOffset = postCreate.search(publishAdmission);
const receiptAdmissionOffset = postCreate.indexOf("idempotency::admit(");
if (publishAdmissionOffset < 0 || receiptAdmissionOffset <= publishAdmissionOffset) {
  fail(`${postCreatePath}: immediate and scheduled publication must require author-scoped Publish before receipt admission`);
}
requireAll(postCreatePath, [
  "pub async fn create_post(",
  "idempotency::admit(",
  "idempotency::complete(",
  "idempotency::fail(",
  "txn.rollback().await?",
  "txn.commit().await",
  "Admission::Replay(value)",
]);
requireAll("crates/modules/rustok-blog/src/services/post/mod.rs", [
  "const MAX_POST_METADATA_BYTES: usize = 64 * 1024;",
  "const MAX_POST_CHANNEL_SLUGS: usize = 32;",
  "const MAX_POST_CHANNEL_SLUG_BYTES: usize = 100;",
  "Post metadata cannot exceed",
  "A post cannot target more than",
]);

requireAll("crates/modules/rustok-taxonomy/src/route_key_registry.rs", [
  "localized taxonomy route key",
  "is_unique_constraint(&error)",
]);
requireAll("crates/modules/rustok-taxonomy/src/translation_evidence.rs", [
  "reconcile_route_keys_for_locale_in_tx(",
  'if evidence.operation != "delete"',
]);

requireAll("crates/modules/rustok-blog/src/services/post/mod.rs", [
  "const MAX_POST_METADATA_BYTES: usize = 64 * 1024;",
  "const MAX_POST_CHANNEL_SLUGS: usize = 32;",
  "const MAX_POST_CHANNEL_SLUG_BYTES: usize = 100;",
  "Post metadata cannot exceed",
  "A post cannot target more than",
  "Channel slugs cannot exceed",
]);

requireAll("crates/modules/rustok-taxonomy/src/module_term_mutation.rs", [
  "taxonomy_term_alias::Entity::delete_many()",
  "if existing.slug != slug",
  "let has_existing_alias = taxonomy_term_alias::Entity::find()",
]);

requireAll("crates/modules/rustok-taxonomy/src/owner_category_route_sync.rs", [
  "aliases.remove(&next_slug);",
]);

requireAll("crates/modules/rustok-blog/src/services/post/commands.rs", [
  "security.get_scope(Resource::Tags, Action::Create)",
  "sync_post_tags_in_tx(",
]);

requireAll("crates/modules/rustok-taxonomy/src/services.rs", [
  "pub async fn ensure_module_terms_for_owner_in_tx(",
  "allow_create",
]);

const blogPostRepository = "crates/modules/rustok-blog/src/services/post/repository.rs";
requireAll(blogPostRepository, [
  /\.lock_channel_reference\(\s*txn,\s*tenant_id,\s*rustok_channel_ports::ChannelSelection::Slug\(slug\.clone\(\)\),?\s*\)/,
]);
requireOrdered(blogPostRepository, ".lock_channel_reference(", "blog_post_channel_visibility::Entity::delete_many()");
forbid(blogPostRepository, ["rustok_channel::", "ChannelService::new"]);
forbid("crates/modules/rustok-blog/src/services/post/mod.rs", ["rustok_channel::", "in_process_public_module_read_port"]);


requireAll("crates/modules/rustok-taxonomy/src/services.rs", [
  "if input.scope_type == TaxonomyScopeType::Module",
  "Module-owned Taxonomy terms must be created by the owning module",
]);

requireAllSource("crates/modules/rustok-blog/src/services/tag.rs", tagServiceSource, [
  "enforce_scope(&security, Resource::Tags, Action::Update)?;",
  "enforce_scope(&security, Resource::Tags, Action::Delete)?;",
  "bump_posts_for_tag_relation_removal_in_tx",
  "Expr::col(blog_post::Column::Version).add(1)",
]);

requireAll("crates/modules/rustok-blog/src/services/post/commands.rs", [
  "mod transition;",
  "pub(super) use transition::apply_status_transition_in_tx;",
]);
requireAll("crates/modules/rustok-blog/src/services/post/commands/transition.rs", [
  "txn: &DatabaseTransaction,",
  ".filter(blog_post::Column::TenantId.eq(tenant_id))",
  ".filter(blog_post::Column::AuthorId.eq(expected_author_id))",
  ".filter(blog_post::Column::Status.eq(status_to_storage(expected_status)))",
  ".filter(blog_post::Column::Version.eq(expected_version))",
  ".exec(txn)",
]);
const allowedBlogPostMutationSources = new Set([
  "crates/modules/rustok-blog/src/services/post/commands.rs",
  "crates/modules/rustok-blog/src/services/post/commands/transition.rs",
  "crates/modules/rustok-blog/src/services/post/commands/create.rs",
  "crates/modules/rustok-blog/src/services/post/commands/create/transaction.rs",
  "crates/modules/rustok-blog/src/services/post/repository.rs",
  "crates/modules/rustok-blog/src/services/post/pin.rs",
  "crates/modules/rustok-blog/src/services/tag.rs",
  "crates/modules/rustok-blog/src/services/tag/relations.rs",
  "crates/modules/rustok-blog/src/services/category/commands/delete.rs",
  "crates/modules/rustok-blog/src/services/comment_projection.rs",
  "crates/modules/rustok-blog/src/services/orchestration.rs",
]);
for (const path of rustFiles("crates/modules/rustok-blog/src/services")) {
  if (path.endsWith("_tests.rs") || path.endsWith("/tests.rs") || path.includes("/tests/")) continue;
  if (allowedBlogPostMutationSources.has(path)) continue;
  forbidSource(path, blogProductionCode(read(path)), [
    "blog_post::Entity::update_many",
    "blog_post::ActiveModel",
    "blog_post::Entity::delete_many",
    "blog_post_translation::ActiveModel",
    "blog_post_channel_visibility::Entity::delete_many",
    "blog_post_channel_visibility::ActiveModel",
    "blog_post_tag::Entity::delete_many",
    "blog_post_tag::ActiveModel",
  ]);
}



requireAll("crates/modules/rustok-blog/src/services/post/repository.rs", [
  "pub(super) fn is_unique_constraint(error: &sea_orm::DbErr) -> bool",
]);

requireAll("crates/modules/rustok-blog/src/services/post/repository.rs", [
  ".lock_channel_reference(",
  "txn,",
  "tenant_id,",
  "blog.channel_write_provider_unavailable",
  ".map_err(BlogError::from)?;",
  "identity.id.is_nil() || identity.slug != *slug",
]);
forbid("crates/modules/rustok-blog/src/services/post/repository.rs", [
  "BlogError::validation(error.to_string())",
]);



requireAll("crates/modules/rustok-blog/src/services/post/commands.rs", [
  "PostService::is_unique_constraint(&error)",
  "MAX_POST_SLUG_BYTES",
  "Slug cannot exceed",
]);

requireAll("crates/modules/rustok-blog/src/dto/post.rs", [
  "#[schema(max_length = 1000)]",
  "pub reason: Option<String>,",
]);

requireAll("crates/modules/rustok-blog/src/services/post/commands.rs", [
  "MAX_POST_ARCHIVE_REASON_CHARS",
  "Archive reason cannot exceed",
]);

requireAll("crates/modules/rustok-blog/ports/src/published_post.rs", [
  "pub const MAX_BLOG_POST_SLUG_BYTES: usize = 255;",
]);

requireAll("crates/modules/rustok-blog/src/services/post/mod.rs", [
  "const MAX_POST_SLUG_BYTES: usize = rustok_blog_ports::MAX_BLOG_POST_SLUG_BYTES;",
  "const MAX_POST_EXCERPT_CHARS: usize = 1000;",
  "const MAX_POST_SEO_TITLE_CHARS: usize = 255;",
  "const MAX_POST_SEO_DESCRIPTION_CHARS: usize = 1000;",
  "validate_post_field_length(",
]);

requireAll("crates/modules/rustok-blog/src/dto/post.rs", [
  "max_length = 255",
  "max_length = 1000",
]);

requireAll("crates/modules/rustok-blog/docs/implementation-plan.md", [
  "comment_form_policy = source_verified_hide_on_provider_absence",
  "the composer is available only when Comments is `AVAILABLE`",
  "hiding the composer",
]);

if (failures.length > 0) {
  console.error("Canonical module reference-contract verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("Canonical module reference-contract verification passed for rustok-blog.");

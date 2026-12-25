import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const verifier = join(repoRoot, "scripts/verify/verify-module-reference-contract.mjs");
const blog = "crates/modules/rustok-blog";

// Snapshot real owner sources instead of manufacturing a file of passing markers.
// These tests establish the guard's rejection behavior, never runtime readiness.
const sources = [
  `${blog}/src`,
  `${blog}/ports/src`,
  `${blog}/admin/src`,
  `${blog}/storefront/src`,
  `${blog}/docs/implementation-plan.md`,
  `${blog}/build.rs`,
  `${blog}/rustok-module.toml`,
  "crates/modules/rustok-taxonomy/src",
  "crates/modules/rustok-channel/src/services/channel_service.rs",
  "crates/modules/rustok-channel/src/ports.rs",
  "crates/modules/rustok-channel/embedded/src/lib.rs",
  "crates/modules/rustok-channel/ports/src/postgres_projection.rs",
  "crates/modules/rustok-comments/src/services.rs",
  "crates/modules/rustok-comments/src/entities/comment_thread.rs",
  "crates/libs/rustok-core/src/error/mod.rs",
  "crates/libs/rustok-core/src/registry.rs",
  "scripts/verify/verify-blog-comments-event-projection.mjs",
  "scripts/verify/verify-blog-comments-event-projection.test.mjs",
];

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), "rustok-reference-contract-"));
  t.after(() => {
    assert.equal(dirname(root), resolve(tmpdir()));
    assert.match(basename(root), /^rustok-reference-contract-/);
    rmSync(root, { recursive: true, force: true });
  });
  for (const path of sources) {
    const target = join(root, path);
    mkdirSync(dirname(target), { recursive: true });
    cpSync(join(repoRoot, path), target, { recursive: true });
  }
  return root;
}

function verify(root) {
  const result = spawnSync(process.execPath, [verifier], {
    cwd: repoRoot,
    env: { ...process.env, RUSTOK_VERIFY_REPO_ROOT: root },
    encoding: "utf8",
  });
  assert.ifError(result.error);
  return { status: result.status, output: `${result.stdout}${result.stderr}` };
}

function replace(root, path, before, after, all = false) {
  const target = join(root, path);
  const source = readFileSync(target, "utf8").replaceAll("\r\n", "\n");
  assert.ok(source.includes(before), `fixture mutation drifted: ${path}: ${before}`);
  writeFileSync(target, all ? source.replaceAll(before, after) : source.replace(before, after));
}

test("reference source guard accepts the unchanged owner snapshot", (t) => {
  const result = verify(fixture(t));
  assert.equal(result.status, 0, result.output);
});

const regressions = [
  {
    name: "Blog reaction integration accesses persistence from production code",
    path: `${blog}/src/integrations/reaction_subject.rs`,
    before: "fn blog_reaction_source() -> ReactionSourceSlug {",
    after: "use crate::entities::blog_post;\nfn blog_reaction_source() -> ReactionSourceSlug {",
    diagnostic: /reaction_subject\.rs: forbidden reference-module pattern crate::entities/,
  },
  {
    name: "Channel embedded selection drops the strict tenant filter",
    path: "crates/modules/rustok-channel/embedded/src/lib.rs",
    before: "WHERE tenant_id = $1 AND {predicate} = $2 LIMIT 2",
    after: "WHERE {predicate} = $2 LIMIT 2",
    diagnostic: /embedded\/src\/lib\.rs: missing reference invariant marker WHERE tenant_id/,
  },
  {
    name: "Blog reconstructs a Channel runtime instead of using the selected provider",
    path: `${blog}/src/services/post/mod.rs`,
    before: "channel_availability: crate::BlogChannelAvailability::default(),",
    after: "channel_availability: crate::BlogChannelAvailability::from_port(rustok_channel::in_process_public_module_read_port(db.clone())),",
    diagnostic: /forbidden reference-module pattern rustok_channel::/,
  },
  {
    name: "Blog validates a Channel reference using a different transaction",
    path: `${blog}/src/services/post/repository.rs`,
    before: ".lock_channel_reference(\n                        txn,",
    after: ".lock_channel_reference(\n                        other_txn,",
    diagnostic: /missing reference invariant marker.*lock_channel_reference/,
  },
  {
    name: "Blog stops checking the returned Channel identity",
    path: `${blog}/src/services/post/repository.rs`,
    before: "identity.id.is_nil() || identity.slug != *slug",
    after: "identity.id.is_nil()",
    diagnostic: /missing reference invariant marker identity.id.is_nil/,
  },
  {
    name: "Blog edit admits a receipt before checking that the author may edit",
    path: `${blog}/src/services/post/commands/editorial.rs`,
    before: "        self.authorize_post_update(tenant_id, post_id, &security)\n            .await?;\n        let (operation, rejection)",
    after: "        let (operation, rejection)",
    diagnostic: /commands\/editorial\.rs: editing must authorize the post before admitting its receipt/,
  },
  {
    name: "Blog creation no longer checks Publish for scheduled drafts",
    path: `${blog}/src/services/post/commands/create.rs`,
    before: "if input.publish || input.scheduled_at.is_some() {",
    after: "if input.publish {",
    diagnostic: /immediate and scheduled publication must require author-scoped Publish before receipt admission/,
  },
  {
    name: "pin no-op stops checking an absent predecessor timestamp",
    path: `${blog}/src/services/post/pin.rs`,
    before: "confirm = confirm.filter(blog_post::Column::PinnedAt.is_null());",
    after: "confirm = confirm.filter(blog_post::Column::PinnedAt.is_not_null());",
    diagnostic: /confirm must match the prior pin timestamp, including NULL/,
  },
  {
    name: "comment projection no longer advances its generation with overflow checking",
    path: `${blog}/src/services/comment_projection.rs`,
    before: ".checked_add(1)",
    after: ".wrapping_add(1)",
    diagnostic: /the write fence must increment and persist the projection revision/,
  },
  {
    name: "comment projection reindexes events that do not change the count",
    path: `${blog}/src/services/comment_projection.rs`,
    before: "let post_updated = applied_delta != 0;",
    after: "let post_updated = true;",
    diagnostic: /missing reference invariant marker let post_updated = applied_delta != 0/,
  },
  {
    name: "channel availability accepts inactive channels",
    path: "crates/modules/rustok-channel/ports/src/postgres_projection.rs",
    before: "WHERE is_active\n  AND pg_catalog.to_regclass",
    after: "WHERE TRUE\n  AND pg_catalog.to_regclass",
    diagnostic: /postgres_projection\.rs: missing reference invariant marker WHERE is_active/,
  },
  {
    name: "taxonomy deletion loses the hierarchy lock but keeps the term lock",
    path: "crates/modules/rustok-taxonomy/src/category_delete.rs",
    before: "    crate::lock_category_hierarchy_writer_in_tx(txn, tenant_id).await?;",
    after: "    // crate::lock_category_hierarchy_writer_in_tx(txn, tenant_id).await?;",
    diagnostic: /category_delete\.rs: missing ordered invariant marker crate::lock_category_hierarchy_writer_in_tx/,
  },
  {
    name: "Blog Search adds a production writer after its test module",
    path: `${blog}/src/services/search_projection.rs`,
    before: '        assert_eq!(factory.source_module(), "blog");\n    }\n}',
    after: '        assert_eq!(factory.source_module(), "blog");\n    }\n}\n\nfn unrelated_write(post: blog_post::ActiveModel) {}',
    diagnostic: /search_projection\.rs: forbidden reference-module pattern blog_post::ActiveModel/,
  },
  {
    name: "creation command identity becomes optional",
    path: `${blog}/src/dto/post.rs`,
    before: "pub command_id: Uuid",
    after: "pub command_id: Option<Uuid>",
    diagnostic: /CreatePostInput must require pub command_id: Uuid/,
  },
  {
    name: "creation command bypasses receipt admission",
    path: `${blog}/src/services/post/commands/create.rs`,
    before: "idempotency::admit(",
    after: "untracked_admission(",
    diagnostic: /missing reference invariant marker idempotency::admit/,
  },
  {
    name: "creation commits without receipt completion",
    path: `${blog}/src/services/post/commands/create.rs`,
    before: "idempotency::complete(",
    after: "untracked_completion(",
    diagnostic: /missing reference invariant marker idempotency::complete/,
  },
  {
    name: "native category commands lose nullable field semantics",
    path: `${blog}/admin/src/transport/native_server_adapter/categories.rs`,
    before: "input = leptos::server_fn::codec::Json",
    after: "input = leptos::server_fn::codec::PostUrl",
    diagnostic: /native admin inputs must preserve JSON null, number and string types/,
  },
  {
    name: "native browser calls drop canonical authentication metadata",
    path: `${blog}/admin/src/transport/native_server_adapter.rs`,
    before: "client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient",
    after: "client = leptos::server_fn::client::browser::BrowserClient",
    diagnostic: /native admin browser calls must use canonical auth metadata/,
  },
  {
    name: "native edit encoding loses JSON field semantics",
    path: `${blog}/admin/src/transport/native_server_adapter.rs`,
    before: "input = leptos::server_fn::codec::Json",
    after: "input = leptos::server_fn::codec::PostUrl",
    diagnostic: /native admin inputs must preserve JSON null, number and string types/,
  },
  {
    name: "native widget encoding loses numeric property types",
    path: `${blog}/admin/src/transport/native_server_adapter/widget.rs`,
    before: "input = leptos::server_fn::codec::Json",
    after: "input = leptos::server_fn::codec::PostUrl",
    diagnostic: /native admin inputs must preserve JSON null, number and string types/,
  },
  {
    name: "the mutation surface no longer matches the source contract",
    path: `${blog}/src/graphql/mutation.rs`,
    before: "    async fn ",
    after: "    fn ",
    all: true,
    diagnostic: /expected GraphQL mutation methods/,
  },
  {
    name: "nullable update loses Keep/Set/Clear",
    path: `${blog}/src/dto/post.rs`,
    before: "pub excerpt: Patch<String>",
    after: "pub excerpt: Option<String>",
    diagnostic: /missing reference invariant marker pub excerpt: Patch<String>/,
  },
  {
    name: "backend edit revision becomes optional",
    path: `${blog}/src/dto/post.rs`,
    before: "pub version: i32",
    after: "pub version: Option<i32>",
    diagnostic: /forbidden reference-module pattern pub version: Option<i32>/,
  },
  {
    name: "admin edit revision becomes optional while response revision remains required",
    path: `${blog}/admin/src/model.rs`,
    before: "    pub scheduled_at: Patch<String>,\n    pub version: i32,",
    after: "    pub scheduled_at: Patch<String>,\n    pub version: Option<i32>,",
    diagnostic: /forbidden reference-module pattern pub version: Option<i32>/,
  },
  {
    name: "admin edit loses nullable Patch semantics",
    path: `${blog}/admin/src/model.rs`,
    before: "pub excerpt: Patch<String>",
    after: "pub excerpt: Option<String>",
    diagnostic: /missing reference invariant marker pub excerpt: Patch<String>/,
  },
  {
    name: "editor command loses loaded revision binding",
    path: `${blog}/admin/src/core/commands.rs`,
    before: "Some(post.version) == draft.version",
    after: "post.version > 0",
    diagnostic: /missing reference invariant marker Some\(post.version\) == draft.version/,
  },
  {
    name: "editor command loses requested locale binding",
    path: `${blog}/admin/src/core/commands.rs`,
    before: "post.requested_locale == draft.locale",
    after: "!draft.locale.is_empty()",
    diagnostic: /missing reference invariant marker post.requested_locale == draft.locale/,
  },
  {
    name: "post lifecycle no-ops stop confirming the current snapshot",
    path: `${blog}/src/services/post/commands.rs`,
    before: "Self::confirm_post_snapshot_in_tx(&txn, tenant_id, &post).await?",
    after: "Ok(())",
    all: true,
    diagnostic: /missing reference invariant marker Self::confirm_post_snapshot_in_tx/,
  },
  {
    name: "pin no-ops stop confirming the prior pin state",
    path: `${blog}/src/services/post/pin.rs`,
    before: "confirm_pin_state_in_tx(&txn, tenant_id, &post).await?",
    after: "Ok(())",
    diagnostic: /missing reference invariant marker confirm_pin_state_in_tx/,
  },
  {
    name: "post command drops predecessor CAS",
    path: `${blog}/src/services/post/commands.rs`,
    before: ".filter(blog_post::Column::Version.eq(version))",
    after: ".filter(blog_post::Column::Id.eq(post_id))",
    diagnostic: /missing reference invariant marker Column::Version.eq\(version\)/,
  },
  {
    name: "localized writes invent a fallback locale",
    path: `${blog}/src/services/post/commands.rs`,
    before: "use super::*;",
    after: "use super::*;\nuse rustok_api::PLATFORM_FALLBACK_LOCALE;",
    diagnostic: /forbidden reference-module pattern PLATFORM_FALLBACK_LOCALE/,
  },
  {
    name: "mutation bypasses current tenant authority",
    path: `${blog}/src/graphql/mutation.rs`,
    before: "mutation_tenant_id(tenant, &auth, tenant_id)?",
    after: "tenant_id.unwrap_or(tenant.id)",
    diagnostic: /mutation create_post must resolve current tenant authority/,
  },
  {
    name: "projection changes the business revision",
    path: `${blog}/src/services/comment_projection.rs`,
    before: "blog_post::Column::CommentCount,",
    after: "blog_post::Column::Version,",
    diagnostic: /forbidden reference-module pattern blog_post::Column::Version/,
  },
  {
    name: "GraphQL leaks an internal error string",
    path: `${blog}/src/graphql/query.rs`,
    before: "use super::types::*;",
    after: "use super::types::*;\nfn unsafe_error() { async_graphql::Error::new(error.to_string()); }",
    diagnostic: /forbidden reference-module pattern async_graphql::Error::new/,
  },
  {
    name: "facade exposes private persistence",
    path: `${blog}/src/lib.rs`,
    before: "mod entities;",
    after: "pub mod entities;",
    diagnostic: /forbidden reference-module pattern pub mod entities;/,
  },
  {
    name: "orchestration port exposes private persistence",
    path: `${blog}/src/ports/mod.rs`,
    before: "pub use crate::services::orchestration::*;",
    after: "pub use crate::services::orchestration::*;\npub use crate::entities::blog_post;",
    diagnostic: /forbidden reference-module pattern pub use crate::entities/,
  },
  {
    name: "Blog Category reads import the foreign Taxonomy implementation",
    path: `${blog}/src/services/category/name_projection.rs`,
    before: "use crate::ports::taxonomy::BlogTaxonomyPort;",
    after: "use crate::ports::taxonomy::BlogTaxonomyPort;\nuse rustok_taxonomy::TaxonomyOwnerCategoryReader;",
    diagnostic: /Blog must use its Taxonomy port instead of Taxonomy implementation or entities/,
  },
  {
    name: "Category update drops its writer lock while create retains it",
    path: `${blog}/src/services/category/commands/copy.rs`,
    before: "snapshot from this update transaction.\n        self.taxonomy_port\n            .lock_category_hierarchy_writer_in_tx(&txn, tenant_id)",
    after: "snapshot from this update transaction.\n        self.taxonomy_port\n            .skip_hierarchy_writer_in_tx(&txn, tenant_id)",
    diagnostic: /category\/commands\/copy\.rs: missing ordered invariant marker \.lock_category_hierarchy_writer_in_tx/,
  },
  {
    name: "Tag sync replaces caller create permission with an unconditional grant",
    path: `${blog}/src/services/tag/relations.rs`,
    before: "&normalized_names,\n            allow_create,",
    after: "&normalized_names,\n            true,",
    diagnostic: /tag\.rs: missing reference invariant marker .*ensure_module_tags_in_tx/,
  },
  {
    name: "module no longer composes the actual projection handler",
    path: `${blog}/src/module.rs`,
    before: "BlogCommentProjectionHandler::new",
    after: "MissingProjectionHandler::new",
    diagnostic: /register_event_listeners must inject the host-selected Events bus and optional CommentsThreadPort into the Blog projection handler/,
  },
  {
    name: "service facade exports an undefined symbol",
    path: `${blog}/src/services/mod.rs`,
    before: "pub use post::{",
    after: "pub use post::MissingReferenceSymbol;\npub use post::{",
    diagnostic: /re-export 'MissingReferenceSymbol'.*is not exposed/,
  },
];

for (const regression of regressions) {
  test(`reference source guard rejects when ${regression.name}`, (t) => {
    const root = fixture(t);
    replace(root, regression.path, regression.before, regression.after, regression.all);
    const result = verify(root);
    assert.equal(result.status, 1, result.output);
    assert.match(result.output, regression.diagnostic);
  });
}

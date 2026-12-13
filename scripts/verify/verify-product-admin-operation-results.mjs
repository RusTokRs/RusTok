#!/usr/bin/env node
// RusTok product admin operation-result guardrails.
//
// The mounted Product admin must never discard a lifecycle result: every status
// change, variant update, image write, and product deletion has to surface its
// failure and refresh what the operator sees.

import { readFileSync, readdirSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(scriptDir, '../..');

const failures = [];

function repoPath(relativePath) {
  return path.join(repoRoot, relativePath);
}

function readRepo(relativePath) {
  try {
    return readFileSync(repoPath(relativePath), 'utf8');
  } catch (error) {
    failures.push(
      `${relativePath}: expected readable source (${error.message})`
    );
    return '';
  }
}

function assert(condition, description) {
  if (!condition) {
    failures.push(description);
  }
}

function assertContains(text, value, description) {
  if (!text.includes(value)) {
    failures.push(description);
  }
}

function assertAbsent(text, value, description) {
  if (text.includes(value)) {
    failures.push(description);
  }
}

function assertCount(text, value, expected, description) {
  const actual = text.split(value).length - 1;
  if (actual !== expected) {
    failures.push(`${description} (expected ${expected}, found ${actual})`);
  }
}

const uiDir = 'crates/modules/rustok-product/admin/src/ui';
const editorPath = `${uiDir}/product_editor.rs`;
const variantMutationPath = `${uiDir}/variant_mutation.rs`;
const gridPath = `${uiDir}/product_grid.rs`;
const rootPath = `${uiDir}/mod.rs`;
const libPath = 'crates/modules/rustok-product/admin/src/lib.rs';

const editor = readRepo(editorPath);
const variantMutation = readRepo(variantMutationPath);
const grid = readRepo(gridPath);
const root = readRepo(rootPath);
const lib = readRepo(libPath);

// 1. No lifecycle result may be discarded anywhere in the Product admin UI.
for (const entry of readdirSync(repoPath(uiDir))) {
  if (!entry.endsWith('.rs')) continue;
  const relativePath = `${uiDir}/${entry}`;
  const source = readRepo(relativePath);
  assertAbsent(
    source,
    'let _ = transport::',
    `${relativePath}: lifecycle results must not be discarded (let _ = transport::)`
  );
  assertAbsent(
    source,
    'let _ = crate::transport::',
    `${relativePath}: lifecycle results must not be discarded (let _ = crate::transport::)`
  );
  assertAbsent(
    source,
    'let _ = catalog_transport::',
    `${relativePath}: lifecycle results must not be discarded (let _ = catalog_transport::)`
  );
  assertAbsent(
    source,
    'let _ = crate::catalog_transport::',
    `${relativePath}: lifecycle results must not be discarded (let _ = crate::catalog_transport::)`
  );
}

// 2. The mounted editor reports image, status, and variant failures.
const mediaPanelPath = `${uiDir}/leptos.rs`;
const mediaPanel = readRepo(mediaPanelPath);
const mediaTransportPath = 'crates/modules/rustok-product/admin/src/transport/media_write.rs';
const mediaTransport = readRepo(mediaTransportPath);
assertContains(editor, '<ProductMediaPanel', `${editorPath}: the shared Media panel must stay mounted`);
for (const marker of [
  'media_write::prepare(&saved, request, scope.locale)',
  'media_write::send(tok.clone(), ten.clone(), &pending).await',
  'MediaWriteOutcome::Confirmed(settled)',
  'MediaWriteOutcome::Rejected(settled, message)',
  'MediaWriteOutcome::Unknown(message)',
  'set_error.set(Some(message))',
  'on_media_mutated.run(pending.scope.product_id)',
  'write_journal::store(&pending, &settled)',
  'auth_scope.try_get_untracked() != Some(stamp)',
  'submit_media.run(None)'
]) {
  assertContains(mediaPanel, marker, `${mediaPanelPath}: Media writes must surface outcomes and keep explicit retry (${marker})`);
}
for (const marker of [
  'write_journal::store(&ready, &pending)?',
  'write_journal::verify(pending)?',
  'let key = pending.intent.to_string()',
  'Ok(false) =>',
  'extensions.outcome.as_deref() == Some("rejected")',
  'extensions.retryable == Some(false)'
]) {
  assertContains(mediaTransport, marker, `${mediaTransportPath}: immutable Media journal and owner evidence (${marker})`);
}
assertContains(
  editor,
  'status: Some(target_status.clone())',
  `${editorPath}: lifecycle intent must be part of the same catalog save`
);
assertContains(
  editor,
  'attribute_values: if attribute_patches.is_empty()',
  `${editorPath}: typed values must be part of the same catalog save`
);
assertContains(editor, 'document_write::prepare(&saved, draft)', `${editorPath}: document Save must persist the immutable draft before owner IO`);
assertContains(editor, 'send(pending, true)', `${editorPath}: explicit replay must use the saved document`);
const documentTransport = readRepo('crates/modules/rustok-product/admin/src/transport/document_write.rs');
for (const marker of ['write_journal::store(&ready, &pending)?', 'let key = pending.intent.to_string()', 'product_lifecycle_graphql::create_product(', 'product_lifecycle_graphql::update_product(']) {
  assertContains(documentTransport, marker, `document recovery transport: missing ${marker}`);
}
const documentSave = editor.slice(
  editor.indexOf('let save_product ='),
  editor.indexOf('let save_variant =')
);
const variantSave = editor.slice(
  editor.indexOf('let save_variant ='),
  editor.indexOf('let page_title =')
);
assert(
  !documentSave.includes('catalog_transport::update_product_variant') &&
    !documentSave.includes('variant_update_request.set('),
  `${editorPath}: document Save/Publish must not silently submit a second Variant command`
);
assertContains(
  variantSave,
  'variant_update_request.set(Some((target_id, draft)))',
  `${editorPath}: the explicit Variant action must enqueue its own request`
);
assertContains(
  editor,
  'update_request=variant_update_request',
  `${editorPath}: the editor must bind the action to the Variant mutation section`
);
assertContains(
  variantMutation,
  'catalog_transport::update_product_variant_with_key(',
  `${variantMutationPath}: the Variant mutation section must use the canonical gateway`
);
assertContains(
  variantMutation,
  '{text("product-variantMutation-rejectedUpdate")} {text(variant_mutation::refusal_key(&code))}',
  `${variantMutationPath}: an owner-rejected Variant update must reach the operator`
);
assertContains(
  editor,
  'Product document saved. Variant changes are saved separately.',
  `${editorPath}: document acknowledgement must state the separate Variant scope`
);
assertContains(
  editor,
  'Save only this variant',
  `${editorPath}: the independent Variant command must be operator-visible`
);
assertCount(
  editor,
  '<Show when=move || error_msg.get().is_some()>',
  1,
  `${editorPath}: the editor must keep exactly one error surface`
);
assert(
  (editor.match(/set_error_msg\.set\(/g) ?? []).length >= 6,
  `${editorPath}: every lifecycle failure path must set the editor error surface`
);

// 3. The mounted grid journals bulk and quick mutations and reports each outcome.
const catalogWrite = readRepo('crates/modules/rustok-product/admin/src/transport/catalog_write.rs');
for (const marker of [
  'catalog_write::prepare(&saved, operation, ids, scope.locale)',
  'catalog_write::send_next(tok.clone(), ten.clone(), &pending).await',
  'write_journal::store(&pending, &settled)',
  'Confirmed: {confirmed}; rejected: {rejected}; pending: {pending}',
  'on:click=retry_batch',
  'catalog_write::editor_pending(&scope, id)'
]) {
  assertContains(grid, marker, `${gridPath}: catalog recovery missing ${marker}`);
}
for (const marker of [
  'product_lifecycle_graphql::change_product_status(',
  'product_lifecycle_graphql::delete_product(',
  'let key = item.key.to_string()',
  'Ok(false) => Ok(CatalogItemOutcome::Unknown',
  'extensions.retryable == Some(false)'
]) {
  assertContains(catalogWrite, marker, `catalog owner gateway: missing ${marker}`);
}
assertAbsent(grid, 'catalog_transport::delete_product(', `${gridPath}: unjournaled delete`);
assertAbsent(grid, 'catalog_transport::change_product_status(', `${gridPath}: unjournaled status`);
assertCount(grid, '<Show when=move || error_msg.get().is_some()>', 1,
  `${gridPath}: the grid must keep exactly one command error surface`);
assertContains(editor, 'catalog_write::blocks_product(&scope)', `${editorPath}: pending catalog target must fence new editor writes`);

// 4. The mounted surface composes every read and write through the canonical
//    transport facade, and the typed attribute editor is mounted on the editor
//    page instead of staying behind an unmounted surface.
assertContains(
  lib,
  'pub use ui::ProductAdmin;',
  `${libPath}: the mounted admin entry point must stay exported`
);
assertContains(
  lib,
  'pub mod catalog_transport;',
  `${libPath}: the canonical Product admin transport facade must stay wired`
);
assertAbsent(
  root,
  'let _ = transport::',
  `${rootPath}: the mounted router must not discard lifecycle results`
);
assertAbsent(
  lib,
  'pub use ui::leptos::ProductAdmin as LeptosProductAdmin;',
  `${libPath}: the unmounted reference composition must not be advertised as a crate-root admin`
);
assertAbsent(
  lib,
  'pub use ui::catalog_admin::ProductAdmin as CatalogProductAdmin;',
  `${libPath}: the unmounted catalog composition must not be advertised as a crate-root admin`
);

const gridSource = readRepo(gridPath);
const editorSource = readRepo(editorPath);

for (const marker of [
  'build_product_admin_list_input(',
  'catalog_transport::fetch_admin_catalog_facets(',
  'catalog_transport::fetch_products(',
  'catalog_transport::fetch_catalog_search_options(',
  'name="category_id"',
  'name="sort_by"',
  'name="sort_direction"',
  'name="attribute_filters"'
]) {
  assertContains(
    gridSource,
    marker,
    `${gridPath}: the mounted list must consume the owner catalog contract (${marker})`
  );
}
for (const marker of [
  'catalog_transport::fetch_effective_product_form(',
  '<ProductAttributeValuesSection'
]) {
  assertContains(
    editorSource,
    marker,
    `${editorPath}: the mounted editor must own the typed attribute-value flow (${marker})`
  );
}

if (
  editor.includes(
    'let status_result = catalog_transport::change_product_status('
  )
) {
  failures.push(
    `${editorPath}: document save must not issue a second status command`
  );
}
const leptosAdapter = readRepo(`${uiDir}/leptos.rs`);
for (const marker of [
  'pub(crate) fn ProductAttributeValuesSection(',
  'state.refresh_values(values)',
  'catalog_transport::clear_detached_product_attribute_values(',
  'TypedProductAttributeField'
]) {
  assertContains(
    leptosAdapter,
    marker,
    `${uiDir}/leptos.rs: the shared Leptos attribute adapter must stay complete (${marker})`
  );
}

// --- Authoring surfaces: variant axes and category-schema authoring must stay
// reachable from the mounted admin on both surfaces (PROD-AXES-001,
// PROD-SCHEMA-UI-001). A read-only placeholder here is a regression.
assertContains(
  editorSource,
  '<ProductVariantAxesSection',
  `${editorPath}: the mounted editor must own the variant-axis authoring surface`
);
assertAbsent(
  editorSource,
  'variant_axes_str',
  `${editorPath}: the read-only variant-axis placeholder must not come back`
);
assertAbsent(
  editorSource,
  'Comma-separated attribute axes',
  `${editorPath}: the read-only variant-axis placeholder must not come back`
);

// Axes and standalone creation use the shared durable journal, not the memory-only
// lifecycle retry registry. Canonical reachability is also pinned by PROD-AXES-001.
const axisGraphql = readRepo(
  'crates/modules/rustok-product/admin/src/transport/variant_axes_graphql.rs'
);
for (const marker of [
  'setProductVariantAxes(idempotencyKey: $idempotencyKey, productId: $productId, input: $input)',
  'execute_with_metadata(',
  'definitive_refusal('
]) {
  assertContains(
    axisGraphql,
    marker,
    `variant_axes_graphql.rs: axes keep the existing command and explicit owner outcome (${marker})`
  );
}
for (const [file, marker] of [
  ['core/variant_axes.rs', 'WriteJournal<AxisJournalPhase>'],
  ['core/variant_create.rs', 'WriteJournal<VariantCreatePhase>'],
  ['transport/write_journal.rs', 'expected.can_transition_to(next)'],
  ['transport/variant_axes.rs', 'set_variant_axes_native('],
  ['transport/variant_create.rs', 'create_variant_native('],
  [
    'catalog_transport.rs',
    'transport::variant_axes::{preview_variant_axes, set_variant_axes}'
  ],
  ['catalog_transport.rs', 'transport::variant_create::create_product_variant'],
  ['ui/variant_axes.rs', 'catalog_transport::set_variant_axes('],
  ['ui/variant_create.rs', 'catalog_transport::create_product_variant(']
]) {
  assertContains(
    readRepo(`crates/modules/rustok-product/admin/src/${file}`),
    marker,
    `${file}: mounted callers must keep the selected durable write chain (${marker})`
  );
}
assertContains(
  editorSource,
  '<ProductVariantCreateSection',
  `${editorPath}: standalone creation and recovery must stay mounted outside the document`
);
assertContains(
  leptosAdapter,
  'use super::product_editor::ProductEditorPage;',
  '<ProductEditorPage is_new=false product_id=product_id />',
  `${uiDir}/leptos.rs: reference selection must reuse the routed recovery editor`
);

const attributesPage = readRepo(`${uiDir}/attributes.rs`);
for (const marker of [
  'use super::leptos::ProductSchemaAuthoringCard;',
  '<ProductSchemaAuthoringCard locale='
]) {
  assertContains(
    attributesPage,
    marker,
    `${uiDir}/attributes.rs: the mounted attribute page must expose schema authoring (${marker})`
  );
}
for (const marker of [
  'pub fn ProductSchemaAuthoringCard(locale: Option<String>)',
  'fn apply_schema_authoring_result(',
  'catalog_transport::set_category_schema_mode(',
  'catalog_transport::create_product_attribute_schema_group(',
  'catalog_transport::create_category_attribute_group(',
  'catalog_transport::bind_schema_attribute(',
  'catalog_transport::bind_category_attribute('
]) {
  assertContains(
    leptosAdapter,
    marker,
    `${uiDir}/leptos.rs: the schema authoring card must drive the five owner commands (${marker})`
  );
}
assertAbsent(
  leptosAdapter,
  'let _ = catalog_transport::',
  `${uiDir}/leptos.rs: owner command results must not be discarded`
);

// Next admin must expose the same authoring surfaces.
const nextApi = readRepo(
  'apps/next-admin/packages/rustok-product/src/api/products.ts'
);
for (const marker of [
  'export const SET_VARIANT_AXES_MUTATION',
  'export async function setVariantAxes(',
  'setProductVariantAxes: VariantAxisConfig[]'
]) {
  assertContains(
    nextApi,
    marker,
    `apps/next-admin/packages/rustok-product/src/api/products.ts: the Next admin must keep the axis write (${marker})`
  );
}
assertContains(
  readRepo('apps/next-admin/packages/rustok-product/src/api/attributes.ts'),
  'export async function createProductAttributeSchemaGroup(',
  'apps/next-admin/packages/rustok-product/src/api/attributes.ts: the Next admin must keep schema-group creation'
);
assertContains(
  readRepo('apps/next-admin/packages/rustok-product/src/index.ts'),
  "export * from './components/attributes/schema-authoring-card';",
  'apps/next-admin/packages/rustok-product/src/index.ts: the schema authoring card must stay exported'
);
assertContains(
  readRepo(
    'apps/next-admin/packages/rustok-product/src/pages/attributes-page.tsx'
  ),
  '<SchemaAuthoringCard',
  'apps/next-admin/packages/rustok-product/src/pages/attributes-page.tsx: the schema authoring card must stay mounted'
);
const nextAuthoringPage = readRepo(
  'apps/next-admin/packages/rustok-product/src/pages/attributes-page.tsx'
);
for (const marker of [
  'await dispatch(opts, payload, locale)',
  'onSetSchemaMode={write(setCatalogCategorySchemaMode)}',
  'onCreateSchemaGroup={write(createProductAttributeSchemaGroup)}',
  'onCreateCategoryGroup={write(createCategoryAttributeGroup)}',
  'onBindSchemaAttribute={write(bindSchemaAttribute)}',
  'onBindCategoryAttribute={write(bindCategoryAttribute)}'
]) {
  assertContains(
    nextAuthoringPage,
    marker,
    `Next attribute workspace must bind each authoring command to the owner transport (${marker})`
  );
}

if (failures.length > 0) {
  console.error('[verify-product-admin-operation-results] failures:');
  for (const failure of failures) {
    console.error(`  - ${failure}`);
  }
  process.exit(Math.min(failures.length, 255));
}

console.log(
  '[verify-product-admin-operation-results] Mounted Product admin surfaces every lifecycle result, consumes the canonical transport facade, and owns the typed attribute-value flow'
);

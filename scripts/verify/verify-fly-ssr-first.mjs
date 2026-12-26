// The SSR-first runtime is only as real as its controls: importing the control-contract gate
// here makes every run of this gate also prove that the adapter and the Rust views agree.
import './verify-fly-ssr-control-contract.mjs';
import { execFileSync } from 'node:child_process';
import { readFile } from 'node:fs/promises';

const paths = {
  appsAdmin: 'apps/admin/Cargo.toml',
  appsAdminMain: 'apps/admin/src/main.rs',
  appsAdminShell: 'apps/admin/src/app/shell.rs',
  flyBrowserCargo: 'crates/ui/fly/browser/Cargo.toml',
  flyBrowserLib: 'crates/ui/fly/browser/src/lib.rs',
  flyBrowserJs: 'crates/ui/fly/browser/assets/fly-browser.js',
  flyLeptosCargo: 'crates/ui/fly/leptos/Cargo.toml',
  flyLeptosRoot: 'crates/ui/fly/leptos/src/root.rs',
  flyLeptosBrowserRuntime: 'crates/ui/fly/leptos/src/browser_runtime.rs',
  runtimePipeline: 'crates/ui/fly/src/runtime_pipeline.rs',
  pageBuilderLib: 'crates/modules/rustok-page-builder/src/lib.rs',
  pageBuilderBrowserHost: 'crates/modules/rustok-page-builder/src/browser_host.rs',
  adminCargo: 'crates/modules/rustok-page-builder/admin/Cargo.toml',
  adminAdapter: 'crates/modules/rustok-page-builder/admin/src/ui/browser_adapter.rs',
  adminCanvas: 'crates/modules/rustok-page-builder/admin/src/editor/modular_canvas.rs',
  adminEditorMod: 'crates/modules/rustok-page-builder/admin/src/editor/mod.rs',
  adminCanvasDocument: 'crates/modules/rustok-page-builder/admin/src/editor/canvas_document.rs',
  adminIsolatedCanvas: 'crates/modules/rustok-page-builder/admin/src/editor/isolated_canvas.rs',
  adminServerPreview: 'crates/modules/rustok-page-builder/admin/src/editor/server_preview.rs',
  flyRender: 'crates/ui/fly/src/render.rs',
  browserIntent: 'crates/modules/rustok-page-builder/admin/src/browser_intent.rs',
  capabilityAccess: 'crates/modules/rustok-page-builder/admin/src/capability_access.rs',
  draftSession: 'crates/modules/rustok-page-builder/admin/src/draft_session.rs',
  ssrAssets: 'crates/modules/rustok-page-builder/admin/src/editor/ssr_assets.rs',
  pagesCargo: 'crates/modules/rustok-pages/admin/Cargo.toml',
  pagesContributionBrowser: 'crates/modules/rustok-pages/admin/src/contribution_browser_intent.rs',
  pagesProblem: 'crates/modules/rustok-pages/admin/src/browser_problem.rs',
  pagesLib: 'crates/modules/rustok-pages/admin/src/lib.rs',
  localeEn: 'crates/modules/rustok-page-builder/admin/locales/en.ftl',
  localeRu: 'crates/modules/rustok-page-builder/admin/locales/ru.ftl',
};

const source = Object.fromEntries(
  await Promise.all(
    Object.entries(paths).map(async ([key, path]) => [key, await readFile(path, 'utf8')]),
  ),
);
const failures = [];
const requireMarker = (key, marker, message) => {
  if (!source[key].includes(marker)) failures.push(message);
};
const rejectMarker = (key, marker, message) => {
  if (source[key].includes(marker)) failures.push(message);
};
const requireMarkers = (key, markers, label) => {
  for (const marker of markers) requireMarker(key, marker, `${label} is missing ${marker}`);
};
const flattenKeys = (value, prefix = '') => Object.entries(value).flatMap(([key, nested]) => {
  const path = prefix ? `${prefix}.${key}` : key;
  return nested && typeof nested === 'object' && !Array.isArray(nested)
    ? flattenKeys(nested, path)
    : [path];
}).sort();

// A native composition may select module packages alongside SSR (e.g. ui-blog).
// Inspect feature membership, not the spelling or order of the default array.
const cargoFeatures = (manifest) => {
  const lines = manifest.split(/\r?\n/);
  const start = lines.findIndex((line) => /^\s*\[features\]\s*(?:#.*)?$/.test(line));
  if (start < 0) return new Map();
  const end = lines.findIndex((line, index) => index > start && /^\s*\[/.test(line));
  const table = lines.slice(start + 1, end === -1 ? lines.length : end)
    .map((line) => line.replace(/#.*$/, ''))
    .join('\n');
  return new Map(
    Array.from(table.matchAll(/^[ \t]*(?:"([^"]+)"|'([^']+)'|([\w+-]+))[ \t]*=[ \t]*\[([^\]]*)\]/gm), ([, basicKey, literalKey, bareKey, body]) => [
      basicKey ?? literalKey ?? bareKey,
      Array.from(body.matchAll(/(["'])([^"'\r\n]+)\1/g), ([, , item]) => item),
    ]),
  );
};
const appFeatures = cargoFeatures(source.appsAdmin);
const enabledByDefault = new Set();
const pending = ['default'];
while (pending.length > 0) {
  const feature = pending.pop();
  if (enabledByDefault.has(feature)) continue;
  enabledByDefault.add(feature);
  pending.push(...(appFeatures.get(feature) ?? []));
}
for (const feature of [
  'ssr',
  'leptos/ssr',
  'dep:axum',
  'dep:tokio',
  'rustok-page-builder-admin/ssr',
  'rustok-pages-admin/ssr',
]) {
  if (!enabledByDefault.has(feature)) {
    failures.push(`native admin defaults must activate SSR feature "${feature}"`);
  }
}
for (const feature of enabledByDefault) {
  if (/(?:^|\/)(?:csr|hydrate)$/.test(feature)) {
    failures.push(`native admin defaults must not activate browser-only feature "${feature}"`);
  }
}

requireMarkers('appsAdmin', [
  'wasm-bindgen = { version = "0.2", optional = true }',
  'web-sys = { version = "0.3", optional = true',
], 'native admin SSR profile');
for (const forbidden of [
  'leptos = { workspace = true, features = ["csr"] }',
  'leptos_i18n = { workspace = true, features = ["csr"] }',
]) {
  rejectMarker('appsAdmin', forbidden, `apps/admin must not force ${forbidden}`);
}
requireMarkers('appsAdminMain', [
  '#[tokio::main(flavor = "local")]',
  'generate_route_list(App)',
  '/api/admin/pages/{page_id}/builder/intents',
  'rustok_auth_ui::transport::fetch_current_user(',
  'dispatch_pages_browser_intent_with_sections(\n            snapshot,\n            envelope,\n            editor_capabilities,\n            section_blocks,',
  'fetch_module_navigation_slugs(',
  'PagesSectionBlockAdmission::from_enabled_modules(modules.iter().map(String::as_str))',
  'pages_editor_capabilities_for_snapshot(role_capabilities, &rollout)',
  'PagesBrowserIntentProblem',
  'let problem = PagesBrowserIntentProblem::from(&error);',
  'StatusCode::from_u16(problem.status)',
  'serde_json::to_value(problem)',
], 'native admin Page Builder adapter');
for (const forbidden of [
  'auth.user.as_ref().map(|user| user.role.as_str())',
  'BrowserCapabilityAccessError::Denied(_)',
  'PagesBrowserIntentError::PageNotFound',
  '"code": "FLY_CAPABILITY_DENIED"',
]) {
  rejectMarker('appsAdminMain', forbidden, `admin host must not own ${forbidden}`);
}
requireMarkers('appsAdminShell', [
  '<!DOCTYPE html>',
  '<App/>',
  'intentionally omits `HydrationScripts`',
], 'classic server-rendered admin shell');

requireMarkers('flyBrowserCargo', [
  'name = "fly-browser"',
  'serde = { workspace = true, features = ["derive"] }',
  'serde_json.workspace = true',
], 'standalone Fly browser protocol crate');
for (const forbidden of ['wasm-bindgen', 'wasm_bindgen', 'web-sys', 'web_sys']) {
  rejectMarker('flyBrowserCargo', forbidden, `fly-browser Cargo must not depend on ${forbidden}`);
  rejectMarker('flyBrowserLib', forbidden, `fly-browser Rust contract must not depend on ${forbidden}`);
}
requireMarkers('flyBrowserLib', [
  'FLY_BROWSER_ADAPTER_JS',
  'pub enum BrowserIntentKind',
  'pub const ALL: [Self; 53]',
  'pub struct BrowserIntentEnvelope',
  'pub fn kind(&self) -> Option<BrowserIntentKind>',
  'pub fn is_mutating(&self)',
  'Self::UpsertAsset => "upsert_asset"',
  'Self::RemoveAsset => "remove_asset"',
  'Self::SelectAsset => "select_asset"',
  'intent_kind_names_are_unique_and_round_trip',
], 'framework-neutral typed browser protocol');
// The `ALL` array's length is part of the protocol vocabulary, so it is a byte-exact marker. That
// makes it possible for the marker to disagree with the enum it describes — a variant added without
// the count updated, or the count padded to make the marker pass. Derive the count from the enum
// body itself so the marker cannot be maintained by hand into a lie.
const intentVocabulary = /pub enum BrowserIntentKind \{([\s\S]*?)\n\}/.exec(source.flyBrowserLib);
const derivedIntentKinds = intentVocabulary
  ? intentVocabulary[1]
      .split('\n')
      .filter((line) => /^ {4}[A-Z][A-Za-z]*,$/.test(line))
      .length
  : 0;
if (derivedIntentKinds === 0) {
  failures.push('the browser intent vocabulary cannot be read from `BrowserIntentKind`');
} else if (!source.flyBrowserLib.includes(`pub const ALL: [Self; ${derivedIntentKinds}]`)) {
  failures.push(
    `\`BrowserIntentKind::ALL\` is not declared with the ${derivedIntentKinds} variants the enum has`,
  );
}

requireMarkers('flyBrowserJs', [
  'export class FlyBrowserAdapter',
  'event.source !== this.iframe.contentWindow',
  'event.origin !== this.expectedOrigin',
  'credentials: "same-origin"',
  'this.activeDrag',
  'draft_token:',
  'draft_generation:',
  'globalThis.location.reload()',
], 'progressive enhancement browser bridge');

requireMarkers('flyLeptosCargo', [
  'default = ["ssr"]',
  'ssr = ["leptos/ssr"]',
  'wasm-client = [',
  'dep:wasm-bindgen',
  'dep:web-sys',
], 'fly-leptos optional WASM profile');
requireMarkers('flyLeptosRoot', [
  '#[cfg(all(target_arch = "wasm32", feature = "wasm-client"))]',
  'mod browser_interaction;',
  'mod browser_runtime;',
  'RealDomInlineEditSubscription',
  'attach_real_dom_inline_editing',
], 'fly-leptos browser module gate');
requireMarkers('flyLeptosBrowserRuntime', [
  'pub use fly_web::{',
  'RealDomInlineEditSubscription',
  'attach_real_dom_inline_editing',
], 'feature-gated real-DOM inline editor owner re-export');
rejectMarker(
  'flyLeptosRoot',
  '#[cfg(target_arch = "wasm32")]',
  'fly-leptos browser modules must require the explicit wasm-client feature',
);

requireMarker(
  'pageBuilderLib',
  'pub mod browser_host;',
  'Page Builder core must export the browser host contract',
);
requireMarkers('pageBuilderBrowserHost', [
  'PAGE_BUILDER_BROWSER_ADAPTER',
  'PAGE_BUILDER_BROWSER_HOST_BOOTSTRAP_JS',
  'PageBuilderBrowserModuleOptions',
  'PageBuilderBrowserModuleDescriptor',
  'pub nonce: Option<String>',
  'page_builder_browser_module',
  'PAGE_BUILDER_BROWSER_SCRIPT_TYPE',
  'escape_browser_config_for_inline_script',
  'FlyBrowser?.bootstrap?.(__flyBrowserConfig)',
  'Symbol.for("fly.browser.ssr.controls")',
  'adapters: new WeakSet()',
  'fly:browser-ready',
  'adapter.abortController?.signal',
  'data-fly-intent-form',
  '__flyFormPayload',
  'delete payload[name]',
  'history.replaceState',
], 'framework-neutral Page Builder browser host');
for (const forbidden of [
  'autoMount === false',
  'FlyBrowser?.mountAll(__flyBrowserConfig)',
  'use leptos',
  'use dioxus',
]) {
  rejectMarker(
    'pageBuilderBrowserHost',
    forbidden,
    `Page Builder browser host must not own ${forbidden}`,
  );
}

requireMarkers('adminCargo', [
  'default = ["ssr", "browser-js"]',
  'browser-js = [\n  "dep:wasm-bindgen",\n  "dep:wasm-bindgen-futures",\n  "dep:js-sys",\n  "dep:web-sys",\n]',
  'wasm-client = ["fly-leptos/wasm-client", "fly-web/wasm-client", "browser-js"]',
  'fly-browser = { path = "../../../ui/fly/browser" }',
  'fly-leptos = { path = "../../../ui/fly/leptos", default-features = false }',
], 'Page Builder admin feature boundary');
requireMarkers('adminAdapter', [
  'FLY_BROWSER_ADAPTER_JS',
  'PageBuilderBrowserModuleOptions',
  'page_builder_browser_module',
  'script_nonce: Option<String>',
  'type=script_type',
  'data-fly-browser-adapter=adapter',
  'nonce=nonce',
  'inner_html=source',
], 'thin Leptos browser adapter component');
for (const forbidden of [
  '__flyFormPayload',
  'fly:browser-ready',
  'adapter.abortController?.signal',
  'Symbol.for("fly.browser.ssr.controls")',
  'history.replaceState',
  'autoMount === false',
  'FlyBrowser?.mountAll(__flyBrowserConfig)',
]) {
  rejectMarker('adminAdapter', forbidden, `Leptos browser adapter must not own ${forbidden}`);
}
requireMarkers('adminCanvas', [
  'data-fly-browser-root="true"',
  'data-fly-runtime="ssr"',
  'data-fly-intent-endpoint',
  '<CapabilityPolicyPanel',
  'provider_status=capability_provider_status',
  '<SsrInternalPageLinkPanel runtime=ssr_internal_link_runtime />',
  '<SsrActionsFormsPanel runtime=ssr_actions_forms_runtime />',
  '<SsrAssetPanel runtime=ssr_assets_runtime />',
], 'SSR authoring canvas');
requireMarkers('adminEditorMod', [
  'mod ssr_forms;',
  'mod ssr_internal_link;',
  'mod ssr_actions_forms;',
  'mod ssr_assets;',
  'SsrInternalPageLinkPanel',
  'SsrActionsFormsPanel',
  'SsrAssetApplyRequest, SsrAssetPanel, SsrAssetRemoveRequest, SsrAssetUpsertRequest,',
], 'SSR editor module graph');
requireMarkers('ssrAssets', [
  'pub fn ssr_asset_upsert_intent(',
  'pub fn ssr_asset_remove_intent(',
  'pub fn ssr_asset_apply_intent(',
  'source_allowed(&descriptor.source, descriptor.kind, &AssetPolicy::default())',
  'data-fly-intent-form="upsert_asset"',
  'data-fly-intent-form="select_asset"',
  'data-fly-intent-form="remove_asset"',
], 'SSR asset authoring module');
requireMarkers('browserIntent', [
  'pub fn dispatch_browser_intent(',
  'RevisionConflict',
  'ProjectHashConflict',
  'ssr_form_intent',
  'GrapesJsCodec::encode_value',
], 'classic SSR intent dispatcher');
requireMarkers('capabilityAccess', [
  'use fly_browser::{BrowserIntentEnvelope, BrowserIntentKind};',
  'pub enum BrowserCapabilityAccessError',
  'Denied(#[from] BrowserCapabilityDenial)',
  'Dispatch(#[from] BrowserIntentDispatchError)',
  'Result<(), BrowserCapabilityAccessError>',
  'let Some(kind) = envelope.kind()',
  'BrowserIntentKind::SelectAsset =>',
], 'typed SSR capability preflight');
for (const forbidden of ['CAPABILITY_DENIAL_PREFIX', 'match envelope.intent.as_str()']) {
  rejectMarker('capabilityAccess', forbidden, `capability preflight must not contain ${forbidden}`);
}
requireMarkers('draftSession', [
  'pub runtime_context: Value',
  'commit_with_context',
  'GenerationConflict',
], 'versioned SSR draft session');

const pipelineStages = [
  'materialize_project_locale_context(document, input_context)',
  'materialize_project_translations(document, &locale_policy_context)',
  'materialize_runtime_locale_context(&translation_context)',
  'materialize_localized_page_metadata(document, &localized_input_context)',
  'materialize_context(&localized_document, &localized_input_context)',
  'prepare_scoped_bindings(&localized_document, &effective_context)',
  'materialize_runtime_with_scoped_bindings(',
  'validate_internal_page_links_with_routes(',
  'validate_component_actions_with_routes(',
  'materialize_internal_page_links_with_routes(',
  'materialize_component_actions_with_routes(',
];
let previousIndex = -1;
for (const stage of pipelineStages) {
  const index = source.runtimePipeline.indexOf(stage);
  if (index < 0) {
    failures.push(`runtime pipeline is missing ${stage}`);
  } else if (index <= previousIndex) {
    failures.push(`runtime pipeline stage is out of order: ${stage}`);
  }
  previousIndex = index;
}
for (const forbidden of [
  'materialize_context(document, &localized_input_context)',
  'materialize_bindings(document, &effective_context)',
  'materialize_runtime(&document, &effective_context)',
]) {
  rejectMarker('runtimePipeline', forbidden, `runtime pipeline must not regress to ${forbidden}`);
}
requireMarkers('runtimePipeline', [
  'locale_resolution_runs_before_computed_values_and_bindings',
  'internal_page_links_materialize_after_bindings_and_repeaters',
  'actions_and_forms_materialize_in_the_canonical_runtime_pipeline',
  'runtime_binding_can_supply_action_before_native_materialization',
  'runtime_bound_navigation_conflict_is_validated_before_materialization',
], 'runtime pipeline regression coverage');

requireMarkers('pagesCargo', [
  'default = ["ssr"]',
  'rustok-page-builder-admin/ssr',
], 'Pages SSR integration profile');
requireMarkers('pagesContributionBrowser', [
  'pub enum PagesBrowserIntentAccessError',
  'Capability(#[from] BrowserCapabilityAccessError)',
  'Pages(#[from] PagesBrowserIntentError)',
  'let envelope = preflight_pages_intent_with_sections(envelope, capabilities, admission)?;',
  'validate_browser_palette_access(&envelope, &palette_block_access(admission))',
  'editorial_insert_and_drop_require_blog_admission_and_edit_capability',
  'validate_browser_capability_access(&envelope, capabilities)',
  'pages_preflight_preserves_typed_capability_denial',
], 'Pages SSR browser preflight');
requireMarkers('pagesProblem', [
  'pub struct PagesBrowserIntentProblem',
  'pub fn from_error(error: &PagesBrowserIntentAccessError)',
  'code: Some(BROWSER_CAPABILITY_DENIAL_CODE.to_string())',
  'fn status_for_error(',
  'capability_denial_has_stable_problem_contract',
], 'framework-neutral Pages problem mapping');
requireMarkers('pagesLib', [
  'mod browser_problem;',
  'pub use browser_problem::PagesBrowserIntentProblem;',
  'PagesBrowserIntentAccessError,',
], 'Pages typed browser exports');

const parseFtl = (content) => {
  const result = {};
  for (const line of content.split(/\r?\n/)) {
    const match = line.match(/^([a-zA-Z][a-zA-Z0-9_-]*)\s*=\s*(.*)$/);
    if (match) {
      result[match[1]] = match[2].trim();
    }
  }
  return result;
};
const en = parseFtl(source.localeEn);
const ru = parseFtl(source.localeRu);
if (JSON.stringify(flattenKeys(en)) !== JSON.stringify(flattenKeys(ru))) {
  failures.push('Page Builder en/ru locale key parity failed');
}

// Delivery of the adapter to a real host. The default features of `rustok-page-builder-admin` are
// `ssr + browser-js`, but every consumer depends on it with `default-features = false` and names
// the features itself. A consumer that named `ssr` alone compiled the editor with the adapter
// replaced by `<span data-fly-browser-adapter="disabled">`: every control rendered and none worked,
// while the crate's own tests (default features) stayed green.
const manifests = execFileSync('git', ['ls-files', '--', 'Cargo.toml', '*/Cargo.toml'], {
  encoding: 'utf8',
})
  .split('\n')
  .filter(Boolean);
let ssrConsumers = 0;
for (const manifest of manifests) {
  const content = await readFile(manifest, 'utf8');
  for (const [feature, dependencies] of cargoFeatures(content)) {
    if (!dependencies.includes('rustok-page-builder-admin/ssr')) continue;
    ssrConsumers += 1;
    if (!dependencies.includes('rustok-page-builder-admin/browser-js')) {
      failures.push(
        `${manifest}: feature "${feature}" enables rustok-page-builder-admin/ssr without ` +
          'rustok-page-builder-admin/browser-js; that host renders the editor without its adapter',
      );
    }
  }
}
if (ssrConsumers === 0) {
  failures.push('no manifest enables rustok-page-builder-admin/ssr; the delivery check matched nothing');
}

// The standalone admin answers with `script-src ... 'nonce-<n>'` and `style-src ... 'nonce-<n>'`.
// An inline element without that nonce is dropped by the browser, and a `srcdoc` iframe inherits
// the policy. The host therefore hands the nonce to module surfaces as `UiCspNonce`, and the
// editor writes it on the inline elements it renders and on the documents it embeds.
requireMarkers('appsAdminMain', [
  'rustok_ui_core::UiCspNonce::new(nonce.as_str())',
  'provide_context(ui_nonce)',
], 'admin host nonce hand-off');
// The browser build of the same host has no request. It reads the nonce from the script the
// serving host trusted, and provides the same context before the application renders.
requireMarkers('appsAdminMain', [
  'fn document_csp_nonce() -> Option<rustok_ui_core::UiCspNonce>',
  'query_selector("script[nonce]")',
  'if let Some(nonce) = document_csp_nonce() {',
], 'admin browser host nonce hand-off');
requireMarkers('adminCanvas', [
  'use_context::<UiCspNonce>()',
  'script_nonce=browser_script_nonce',
], 'Page Builder adapter script nonce');
requireMarkers('adminIsolatedCanvas', [
  'use_context::<UiCspNonce>()',
  'csp_nonce.as_ref()',
], 'Page Builder canvas nonce');
requireMarkers('adminIsolatedCanvas', [
  'node_ref=iframe_node',
  'if iframe_node.get().is_some()',
  'untrack(&bind_on_mount);',
  'let on_iframe_load = move |_| bind_canvas();',
  'Some((instance, port)) if instance == &expected_instance_id',
  'fly_web::IframeBridgeMessage::RequestSnapshot',
], 'Page Builder hydrated canvas snapshot handshake');
const canvasBind = source.adminIsolatedCanvas.indexOf('bridge_subscription.set_value(Some(subscription));');
const canvasRequest = source.adminIsolatedCanvas.indexOf('fly_web::IframeBridgeMessage::RequestSnapshot');
if (canvasBind < 0 || canvasRequest <= canvasBind) {
  failures.push('Page Builder must subscribe before requesting the iframe snapshot');
}
requireMarkers('adminCanvasDocument', [
  '<style{nonce_attribute}>',
  '<script{nonce_attribute}>',
], 'Page Builder canvas document nonce');
for (const forbidden of ['<style>{}{}</style>', '<script>{script}</script>']) {
  rejectMarker(
    'adminCanvasDocument',
    forbidden,
    `Page Builder canvas document must not render ${forbidden} without the host nonce`,
  );
}

// The server preview has two shapes, and the guarantee differs by shape.
//
// A host without a preview route embeds the composed document through `srcdoc`, so it inherits the
// console's policy and its stylesheet must carry the console's nonce — written by the function that
// owns the envelope. A host with a preview route loads the document by `src`, so it is governed by
// the policy of that response (`rustok-pages-admin`'s preview policy) and needs no nonce at all.
requireMarkers('adminServerPreview', [
  'use_context::<UiCspNonce>()',
  'srcdoc=',
  'preview_endpoint',
  'fly::document_html_with_style_nonce(',
], 'Page Builder server preview transport');

// The attributes are what the browser executes, so the markers above are only half the guarantee.
// Derive both branches from the rendered view, so neither can be dropped while the other keeps the
// markers green.
//
// `src`: a host that serves a preview document must be reachable — a panel that never loads one by
// address cannot show a faithful preview even where the host provides the route (§737).
if (!/\bsrc=/.test(source.adminServerPreview)) {
  failures.push(
    'Page Builder server preview never loads a host-served document by `src`, so a faithful ' +
      'preview cannot be shown even by a host that serves one',
  );
}
for (const reference of source.adminServerPreview.matchAll(/\bsrc=([\w.]+)/g)) {
  if (!/preview_endpoint/.test(reference[1])) {
    failures.push(
      `Page Builder server preview binds \`src\` to \`${reference[1]}\`, which is not the host's ` +
        'preview endpoint',
    );
  }
}

// `srcdoc`: the composed document and its nonce come from one binding. An attribute bound to the
// rendered document directly is the regression this catches, and a marker on the attribute name
// cannot see it.
const previewSrcdocBindings = [];
for (const match of source.adminServerPreview.matchAll(/let (\w+) = ([\s\S]*?);\n/g)) {
  // The `;` has to end the statement, not a nested expression, so the body is read to the next
  // statement boundary: a binding that happens to sit after the call is not the call's result.
  const body = match[2];
  if (!/embedded_preview_document\s*\(/.test(body)) continue;
  if (!/csp_nonce/.test(body)) continue;
  previewSrcdocBindings.push(match[1]);
}
// The attribute may be bound directly or through an expression that chooses between the two
// shapes; either way, every identifier it names has to be one the envelope function produced.
const srcdocExpression = /srcdoc=([^\n]*(?:\n(?!\s*(?:src|srcdoc|hidden|sandbox|title|class|data-)[\w-]*=)[^\n]*)*)/.exec(
  source.adminServerPreview,
)?.[1];
if (!srcdocExpression) {
  failures.push('Page Builder server preview does not bind its frame\'s `srcdoc` to a value');
} else {
  const documentBinding = srcdocExpression.match(/\b(preview_srcdoc|\w*document\w*)\b/)?.[1];
  if (!documentBinding || !previewSrcdocBindings.includes(documentBinding)) {
    failures.push(
      'Page Builder server preview binds `srcdoc` to a document that never passed through ' +
        '`embedded_preview_document` with the host nonce',
    );
  }
}
requireMarkers('flyRender', [
  'pub fn document_html_with_style_nonce(',
  'html.push_str(DOCUMENT_STYLE_OPEN);',
  'after_open.find(DOCUMENT_STYLE_OPEN)',
], 'Fly document envelope nonce');

// Derived, not listed: a view of the editor that renders `srcdoc` embeds a document under the
// host policy, so it reads the nonce the host provided. A third embedded document cannot be
// added without it.
const editorDir = 'crates/modules/rustok-page-builder/admin/src/editor';
const editorSources = execFileSync('git', ['ls-files', '--', `${editorDir}/*.rs`], {
  encoding: 'utf8',
}).split('\n').filter(Boolean);
let embeddingViews = 0;
for (const file of editorSources) {
  const text = await readFile(file, 'utf8');
  if (!/\bsrcdoc=/.test(text)) continue;
  embeddingViews += 1;
  if (!text.includes('use_context::<UiCspNonce>()')) {
    failures.push(`${file} renders srcdoc without reading the host nonce (UiCspNonce)`);
  }
}
if (embeddingViews === 0) {
  failures.push(`no view in ${editorDir} renders srcdoc; the embedded document check matched nothing`);
}

if (failures.length > 0) {
  console.error('Fly SSR-first verification failed:');
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log('Fly SSR-first architecture verified.');

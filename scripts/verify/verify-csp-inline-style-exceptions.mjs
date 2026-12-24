#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, "../..");
const registerPath = "docs/security/csp-inline-style-attribute-exceptions.json";
const serverHeaders = "apps/server/src/middleware/security_headers.rs";
const standaloneHeaders = "apps/admin/src/app/security.rs";
const graphqlController = "apps/server/src/controllers/graphql.rs";
const maxRegisteredSites = 0;
const maxRegisteredFiles = 0;
const failures = [];

function read(relativePath) {
  return fs.readFileSync(path.join(repoRoot, relativePath), "utf8");
}

function exists(relativePath) {
  return fs.existsSync(path.join(repoRoot, relativePath));
}

function normalized(relativePath) {
  return relativePath.split(path.sep).join("/");
}

function collectRustFiles(relativeRoot) {
  const absoluteRoot = path.join(repoRoot, relativeRoot);
  if (!fs.existsSync(absoluteRoot)) return [];

  const files = [];
  const stack = [absoluteRoot];
  while (stack.length > 0) {
    const current = stack.pop();
    for (const entry of fs.readdirSync(current, { withFileTypes: true })) {
      const absolute = path.join(current, entry.name);
      if (entry.isDirectory()) {
        stack.push(absolute);
      } else if (entry.isFile() && entry.name.endsWith(".rs")) {
        files.push(normalized(path.relative(repoRoot, absolute)));
      }
    }
  }
  return files;
}

function isRustHostedUiPath(relativePath) {
  return (
    relativePath.startsWith("apps/admin/src/") ||
    relativePath.startsWith("apps/storefront/src/") ||
    relativePath.includes("/admin/src/") ||
    relativePath.includes("/storefront/src/")
  );
}

function styleAttributeCount(source) {
  let count = 0;
  for (const line of source.split(/\r?\n/)) {
    // Multiline Leptos attributes conventionally start their own line. Rust bindings such as
    // `let style = ...` do not match because `style` is not the first token on the line.
    if (/^\s*style\s*=/.test(line)) {
      count += 1;
      continue;
    }
    // Also cover compact tags such as `<div class="..." style="...">` without treating
    // identifiers like `accent_style =` or ordinary Rust assignments as HTML attributes.
    count += [...line.matchAll(/<[^>\n]*\sstyle\s*=/g)].length;
  }
  return count;
}

for (const [fixture, expected] of [
  ["let style = String::new();", 0],
  ["let accent_style = format!(\"background:{}\", color);", 0],
  ["    style=move || runtime.style()", 1],
  ["    style = progress_width", 1],
  ['<div class="meter" style="width:50%"></div>', 1],
]) {
  const actual = styleAttributeCount(fixture);
  if (actual !== expected) {
    failures.push(
      `inline-style parser fixture ${JSON.stringify(fixture)} expected ${expected}, found ${actual}`,
    );
  }
}

function requireNonEmpty(value, label) {
  if (typeof value !== "string" || value.trim().length === 0) {
    failures.push(`${label} must be a non-empty string`);
  }
}

function requireMarkers(file, markers) {
  const source = read(file);
  for (const marker of markers) {
    if (!source.includes(marker)) failures.push(`${file}: missing required marker ${marker}`);
  }
  return source;
}

function forbidMarkers(file, markers) {
  const source = read(file);
  for (const marker of markers) {
    if (source.includes(marker)) failures.push(`${file}: forbidden legacy marker ${marker}`);
  }
  return source;
}

function productionRustSource(source) {
  const testBoundary = source.search(/^\s*#\[cfg\(test\)\]\s*$/m);
  return testBoundary === -1 ? source : source.slice(0, testBoundary);
}

function withoutDevelopmentPlaygroundPolicy(headers, controller) {
  const normalize = (source) => source.replace(/\s+/g, " ").trim();
  const source = normalize(headers);
  const routes = normalize(controller);
  const admission =
    'fn is_graphql_playground_document(path: &str, method: &axum::http::Method) -> bool { ' +
    'path == "/api/graphql" && method.as_str() == "GET" ' +
    '&& !crate::common::settings::is_production_security_mode() }';
  const selection =
    'if is_graphql_playground_document(path, method) { return csp_nonce .map(|nonce| { ' +
    'GRAPHQL_PLAYGROUND_CSP_TEMPLATE .replace("{nonce}", nonce.source_expression().as_str()) ' +
    '}) .unwrap_or_else(|| API_CSP.to_string()); }';
  const controllerAdmission =
    'async fn graphql_playground(csp_nonce: Option<Extension<CspNonce>>) -> Response { ' +
    'if crate::common::settings::is_production_security_mode() { ' +
    'return graphql_playground_status_response(StatusCode::NOT_FOUND); }';
  const definition = /^const GRAPHQL_PLAYGROUND_CSP_TEMPLATE: &str = "([^"\n]+)";$/m.exec(headers);
  const directives = definition?.[1].split(";").map((item) => item.trim()) ?? [];
  const directiveNames = new Set(directives.map((item) => item.split(/\s+/)[0].toLowerCase()));
  const required = [
    "default-src 'none'",
    "script-src {nonce} https://cdn.jsdelivr.net",
    "script-src-attr 'none'",
    "style-src 'unsafe-inline' https://cdn.jsdelivr.net https://fonts.googleapis.com",
    "style-src-attr 'unsafe-inline'",
  ];
  // Only ignore the existing policy constant if its sole use still requires
  // the exact development GET and nonce, and the handler rejects production too.
  if (
    directiveNames.size !== directives.length ||
    !required.every((item) => directives.includes(item)) ||
    directives.some((item) => /'unsafe-inline'/i.test(item) && !required.includes(item)) ||
    !source.includes(admission) ||
    !source.includes(selection) ||
    !routes.includes(controllerAdmission) ||
    !routes.includes('.route( GRAPHQL_HTTP_PATH, get(graphql_playground).post(graphql_handler), )') ||
    [...headers.matchAll(/\bGRAPHQL_PLAYGROUND_CSP_TEMPLATE\b/g)].length !== 2
  ) {
    return headers;
  }
  return headers.replace(/^const GRAPHQL_PLAYGROUND_CSP_TEMPLATE: &str = "[^"\n]+";$/m, "");
}

function verifyDevelopmentPlaygroundScope() {
  const headers = productionRustSource(read(serverHeaders));
  const controller = productionRustSource(read(graphqlController));
  const constant = /\bconst GRAPHQL_PLAYGROUND_CSP_TEMPLATE\b/;
  if (!constant.test(headers)) return;
  if (!constant.test(withoutDevelopmentPlaygroundPolicy(headers, controller))) {
    const fixtures = [
      [headers.replace('method.as_str() == "GET"\n        && !crate', 'method.as_str() == "GET"\n        && crate'), controller],
      [headers.replace('GRAPHQL_PLAYGROUND_CSP_TEMPLATE\n                    .replace("{nonce}", nonce.source_expression().as_str())', 'GRAPHQL_PLAYGROUND_CSP_TEMPLATE.to_owned()'), controller],
      [headers, controller.replace('if crate::common::settings::is_production_security_mode() {\n        return graphql_playground_status_response', 'if !crate::common::settings::is_production_security_mode() {\n        return graphql_playground_status_response')],
      [headers + '\nconst SECOND_USE: &str = GRAPHQL_PLAYGROUND_CSP_TEMPLATE;\n', controller],
    ];
    for (const [candidateHeaders, candidateController] of fixtures) {
      if (!constant.test(withoutDevelopmentPlaygroundPolicy(candidateHeaders, candidateController))) {
        failures.push("development Playground policy must remain visible to the guard outside the reviewed scope");
      }
    }
  }
}

function forbidProductionMarkers(file, markers) {
  let source = productionRustSource(read(file));
  if (file === serverHeaders || file === standaloneHeaders) {
    // The rich-text frame is the existing separate sandboxed document.
    source = source.replace(/^const RICHTEXT_FRAME_CSP: &str = "[^"\n]+";$/m, "");
  }
  if (file === serverHeaders) {
    source = withoutDevelopmentPlaygroundPolicy(source, productionRustSource(read(graphqlController)));
  }
  for (const marker of markers) {
    if (source.includes(marker)) {
      failures.push(`${file}: forbidden production legacy marker ${marker}`);
    }
  }
  return source;
}

const testOnlyForbiddenFixture = `const POLICY: &str = "style-src-attr 'none'";
#[cfg(test)]
mod tests { const FORBIDDEN: &str = "style-src-attr 'unsafe-inline'"; }`;
if (productionRustSource(testOnlyForbiddenFixture).includes("style-src-attr 'unsafe-inline'")) {
  failures.push("production Rust source parser must exclude cfg(test) negative fixtures");
}
const productionForbiddenFixture = `const POLICY: &str = "style-src-attr 'unsafe-inline'";
#[cfg(test)]
mod tests {}`;
if (!productionRustSource(productionForbiddenFixture).includes("style-src-attr 'unsafe-inline'")) {
  failures.push("production Rust source parser must preserve forbidden production policy markers");
}
verifyDevelopmentPlaygroundScope();

if (!exists(registerPath)) {
  console.error(`Inline-style exception register is missing: ${registerPath}`);
  process.exit(1);
}

let register;
try {
  register = JSON.parse(read(registerPath));
} catch (error) {
  console.error(`Inline-style exception register is invalid JSON: ${error.message}`);
  process.exit(1);
}

if (register.schema_version !== 1) {
  failures.push(`${registerPath}: schema_version must be 1`);
}
requireNonEmpty(register.policy?.directive, `${registerPath}: policy.directive`);
if (register.policy?.directive !== "style-src-attr 'none'") {
  failures.push(`${registerPath}: policy.directive must enforce style-src-attr 'none'`);
}
requireNonEmpty(register.policy?.owner, `${registerPath}: policy.owner`);
requireNonEmpty(register.policy?.approved_on, `${registerPath}: policy.approved_on`);
requireNonEmpty(register.policy?.review_by, `${registerPath}: policy.review_by`);
requireNonEmpty(register.policy?.exit_criteria, `${registerPath}: policy.exit_criteria`);

const reviewBy = Date.parse(`${register.policy?.review_by}T23:59:59Z`);
if (!Number.isFinite(reviewBy)) {
  failures.push(`${registerPath}: policy.review_by must be an ISO date`);
} else {
  const verificationDate = process.env.VERIFICATION_DATE
    ? Date.parse(`${process.env.VERIFICATION_DATE}T00:00:00Z`)
    : Date.now();
  if (!Number.isFinite(verificationDate)) {
    failures.push("VERIFICATION_DATE must be an ISO date when provided");
  } else if (verificationDate > reviewBy) {
    failures.push(
      `${registerPath}: inline-style exception review expired on ${register.policy.review_by}`,
    );
  }
}

const entries = Array.isArray(register.exceptions) ? register.exceptions : [];
if (!Array.isArray(register.exceptions)) {
  failures.push(`${registerPath}: exceptions must be an array`);
}
if (entries.length > maxRegisteredFiles) {
  failures.push(
    `${registerPath}: exception file count ${entries.length} exceeds ratchet ${maxRegisteredFiles}`,
  );
}

const registered = new Map();
for (const [index, entry] of entries.entries()) {
  const label = `${registerPath}: exceptions[${index}]`;
  requireNonEmpty(entry.path, `${label}.path`);
  requireNonEmpty(entry.owner, `${label}.owner`);
  requireNonEmpty(entry.reason, `${label}.reason`);
  requireNonEmpty(entry.constraints, `${label}.constraints`);
  requireNonEmpty(entry.exit_criteria, `${label}.exit_criteria`);

  if (!Number.isInteger(entry.expected_occurrences) || entry.expected_occurrences <= 0) {
    failures.push(`${label}.expected_occurrences must be a positive integer`);
  }
  if (registered.has(entry.path)) {
    failures.push(`${registerPath}: duplicate exception path ${entry.path}`);
  } else {
    registered.set(entry.path, entry);
  }

  if (!exists(entry.path)) {
    failures.push(`${entry.path}: registered inline-style source file does not exist`);
    continue;
  }
  const source = read(entry.path);
  const count = styleAttributeCount(source);
  if (count !== entry.expected_occurrences) {
    failures.push(
      `${entry.path}: expected exactly ${entry.expected_occurrences} style attribute source site(s), found ${count}`,
    );
  }

  const markers = Array.isArray(entry.required_markers) ? entry.required_markers : [];
  if (markers.length === 0) {
    failures.push(`${label}.required_markers must contain at least one source marker`);
  }
  for (const marker of markers) {
    requireNonEmpty(marker, `${label}.required_markers`);
    if (typeof marker === "string" && !source.includes(marker)) {
      failures.push(`${entry.path}: missing required inline-style constraint marker ${marker}`);
    }
  }

  const evidence = Array.isArray(entry.required_evidence) ? entry.required_evidence : [];
  for (const [evidenceIndex, item] of evidence.entries()) {
    const evidenceLabel = `${label}.required_evidence[${evidenceIndex}]`;
    requireNonEmpty(item?.path, `${evidenceLabel}.path`);
    requireNonEmpty(item?.marker, `${evidenceLabel}.marker`);
    if (typeof item?.path !== "string" || !exists(item.path)) {
      failures.push(`${evidenceLabel}: evidence file does not exist`);
      continue;
    }
    if (typeof item?.marker === "string" && !read(item.path).includes(item.marker)) {
      failures.push(`${item.path}: missing required evidence marker ${item.marker}`);
    }
  }
}

const rustFiles = [
  ...collectRustFiles("apps/admin/src"),
  ...collectRustFiles("apps/storefront/src"),
  // `crates/ui` is a first-class UI host, and it is where the grid styled itself
  // through an inline attribute: a scan that skipped the UI crates could not have
  // seen the very site this register exists for.
  ...collectRustFiles("crates/ui"),
  ...collectRustFiles("crates").filter(isRustHostedUiPath),
];
const uniqueRustFiles = [...new Set(rustFiles)].sort();
const observed = new Map();
for (const relativePath of uniqueRustFiles) {
  const count = styleAttributeCount(read(relativePath));
  if (count > 0) observed.set(relativePath, count);
}

for (const [relativePath, count] of observed) {
  if (!registered.has(relativePath)) {
    failures.push(
      `${relativePath}: found ${count} unregistered inline style attribute source site(s)`,
    );
  }
}
for (const relativePath of registered.keys()) {
  if (!observed.has(relativePath)) {
    failures.push(`${relativePath}: stale exception entry has no inline style attribute source site`);
  }
}

const totalSites = [...observed.values()].reduce((sum, value) => sum + value, 0);
if (totalSites > maxRegisteredSites) {
  failures.push(
    `${registerPath}: observed ${totalSites} inline-style sites exceeds ratchet ${maxRegisteredSites}`,
  );
}

const legacyCanvas = "crates/modules/rustok-page-builder/admin/src/editor/admin_canvas.rs";
if (exists(legacyCanvas)) {
  failures.push(`${legacyCanvas}: dead legacy canvas must not be restored`);
}

requireMarkers("crates/ui/rustok-ui-core/src/css.rs", [
  "normalize_css_hex_color",
  "css_hex_accent_class",
  "css_background_accent_class",
  "let warm_threshold = ((u16::from(red) * 3) / 4) as u8",
  "matches!(digits.len(), 3 | 4 | 6 | 8)",
  "character.is_ascii_hexdigit()",
  "bg-gradient-to-b from-sky-500 to-amber-500",
  "#fff;background:url(https://attacker.invalid/x)",
]);
requireMarkers("crates/modules/rustok-taxonomy/src/category_presentation.rs", [
  "pub fn normalize_taxonomy_category_color",
  "matches!(digits.len(), 3 | 4 | 6 | 8)",
  "character.is_ascii_hexdigit()",
  "Category color must use #RGB, #RGBA, #RRGGBB, or #RRGGBBAA",
  "#fff;background:url(https://attacker.invalid/x)",
]);
requireMarkers("crates/modules/rustok-forum/storefront/src/core.rs", [
  "pub accent_class: &'static str",
  "pub fn forum_storefront_accent_class",
  "css_hex_accent_class(color)",
  "accent_class: forum_storefront_accent_class",
]);
forbidMarkers("crates/modules/rustok-forum/storefront/src/core.rs", [
  "accent_style",
  "forum_storefront_accent_style",
  "background:{value}",
]);
requireMarkers("crates/modules/rustok-forum/storefront/src/ui/leptos.rs", [
  'class=format!("absolute inset-y-0 start-0 w-1.5 {}", card.accent_class)',
  "absolute inset-y-0 start-0 w-1.5 bg-primary",
  "absolute inset-y-0 start-0 w-1.5 bg-transparent",
]);
forbidMarkers("crates/modules/rustok-forum/storefront/src/ui/leptos.rs", [
  "style=card.accent_style",
  "card.accent_style",
  "absolute inset-y-0 left-0 w-1.5",
]);
requireMarkers("crates/ui/fly/leptos/src/editor.rs", [
  "fn layer_indent_class",
  '0 => "pl-2"',
  '_ => "pl-[120px]"',
  "layer_indent_uses_a_bounded_class_scale",
]);
forbidMarkers("crates/ui/fly/leptos/src/editor.rs", [
  'style=format!("padding-left:',
]);
requireMarkers("crates/modules/rustok-page-builder/admin/src/editor/isolated_canvas.rs", [
  "struct ViewportSvgGeometry",
  "fn viewport_svg_geometry",
  "data-fly-svg-viewport",
  "<foreignObject",
  "viewBox=move || viewport_geometry.get().view_box",
  "viewport_geometry_preserves_source_dimensions_and_applies_zoom",
  "struct OverlayGeometry",
  "fn overlay_geometry",
  "overlay_geometry_uses_svg_coordinates_without_css_text",
]);
forbidMarkers("crates/modules/rustok-page-builder/admin/src/editor/isolated_canvas.rs", [
  "style=",
  "transform:scale",
  "fn overlay_style",
]);
requireMarkers("crates/modules/rustok-page-builder/admin/src/editor/resize_handles.rs", [
  "struct SvgRectGeometry",
  "fn svg_handle_position",
  "fn resize_handle_cursor_class",
  "<circle",
  "resize_geometry_uses_svg_attributes_and_bounded_cursor_classes",
]);
forbidMarkers("crates/modules/rustok-page-builder/admin/src/editor/resize_handles.rs", [
  "fn rect_style",
  "fn handle_style",
  "style=move ||",
]);

requireMarkers("crates/modules/rustok-forum/admin/src/ui/leptos.rs", [
  "css_background_accent_class(vm.accent_style.as_str())",
  "absolute inset-y-0 left-0 w-1.5",
]);
forbidMarkers("crates/modules/rustok-forum/admin/src/ui/leptos.rs", [
  "style=vm.accent_style",
]);
requireMarkers("apps/admin/src/features/modules/components/modules_list.rs", [
  "let progress_value = build.progress.clamp(0, 100)",
  "<progress",
  'max="100"',
  "value=progress_value",
]);
forbidMarkers("apps/admin/src/features/modules/components/modules_list.rs", [
  "progress_width",
  "style=progress_width",
]);

// Starter/default documents describe text through Fly components. Raw HTML in
// `content` is escaped by the renderer, and an inline `style=` attribute there
// would become visible text that a strict CSP cannot style.
// The starter documents moved out of the admin crate into the shared service
// (`rustok-pages/src/services/starter_presets.rs`); the invariants follow the code.
requireMarkers("crates/modules/rustok-pages/src/services/starter_presets.rs", [
  "fn price_node(",
  "\"tagName\": \"span\"",
  "\"content\": amount",
  "\"content\": \" / month\"",
  "fn assert_no_raw_html_content",
  "fn pricing_starter_publishes_separate_price_text_without_inline_styles",
]);
forbidMarkers("crates/modules/rustok-pages/src/services/starter_presets.rs", [
  "<span style=",
  "<strong>{}</strong>",
  "<h1>{}</h1>",
  "<p>Build this page with Fly.</p>",
  "fn escape_html",
  "escape_html(title)",
]);
requireMarkers("crates/modules/rustok-pages/admin/src/core.rs", [
  "\"tagName\": \"h1\"",
  "\"tagName\": \"p\"",
  "\"content\": title",
  "\"content\": \"Build this page with Fly.\"",
]);
forbidMarkers("crates/modules/rustok-pages/admin/src/core.rs", [
  "<h1>{}</h1>",
  "<p>Build this page with Fly.</p>",
  "fn escape_html",
  "escape_html(title)",
]);

for (const file of [serverHeaders, standaloneHeaders]) {
  requireMarkers(file, [
    "style-src 'self' {nonce}",
    "style-src-attr 'none'",
  ]);
  forbidProductionMarkers(file, [
    "style-src 'self' 'unsafe-inline'",
    "style-src-attr 'unsafe-inline'",
    "RUSTOK_CSP_STRICT_STYLE_ATTRIBUTES",
    "strict_style_attributes_enabled",
    "STRICT_STYLE_TEMPLATE",
  ]);
}

if (failures.length > 0) {
  console.error("CSP inline-style exception verification failed:");
  failures.forEach((failure) => console.error(`✗ ${failure}`));
  process.exit(Math.min(failures.length, 255));
}

console.log(
  `✔ ${totalSites} inline style attribute source site(s) are exactly registered across ${observed.size} Rust-hosted UI file(s); ratchet ${maxRegisteredSites}/${maxRegisteredFiles}; review due ${register.policy.review_by}`,
);

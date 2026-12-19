#!/usr/bin/env node
// Fast source-level guardrail for Leptos hosts in the FFA migration.
// Next.js hosts use a separate package-ownership and contract-parity model.

import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(scriptDir, "../..");

const failures = [];

function repoPath(relativePath) {
  return path.join(repoRoot, relativePath);
}

function readRepo(relativePath) {
  return readFileSync(repoPath(relativePath), "utf8");
}

function fail(message) {
  failures.push(message);
}

function assertExists(relativePath) {
  if (!existsSync(repoPath(relativePath)))
    fail(`${relativePath}: expected file to exist`);
}

function assertMissing(relativePath, description) {
  if (existsSync(repoPath(relativePath))) fail(description);
}

function assertContains(text, pattern, description) {
  const found =
    typeof pattern === "string" ? text.includes(pattern) : pattern.test(text);
  if (!found) fail(description);
}

function assertNotContains(text, pattern, description) {
  const found =
    typeof pattern === "string" ? text.includes(pattern) : pattern.test(text);
  if (found) fail(description);
}

const docs = [
  "docs/UI/README.md",
  "docs/verification/platform-frontend-surfaces-verification-plan.md",
  "apps/admin/src/widgets/app_shell/core.rs",
  "apps/admin/src/widgets/app_shell/sidebar.rs",
  "apps/storefront/src/widgets/header/core.rs",
  "apps/storefront/src/widgets/header/mod.rs",
  "apps/storefront/src/shared/context/enabled_modules.rs",
  "apps/storefront/src/shared/context/enabled_modules_native_server_adapter.rs",
  "apps/storefront/src/shared/context/canonical_route.rs",
  "apps/storefront/src/shared/context/canonical_route_native_server_adapter.rs",
  "apps/storefront/src/shared/context/seo_page_context.rs",
  "apps/storefront/src/shared/context/seo_page_context_native_server_adapter.rs",
  "crates/modules/rustok-workflow/admin/src/lib.rs",
  "crates/modules/rustok-workflow/admin/src/model.rs",
  "crates/modules/rustok-workflow/admin/src/transport/mod.rs",
  "crates/modules/rustok-workflow/admin/src/transport/graphql_adapter.rs",
  "crates/modules/rustok-workflow/admin/src/transport/native_server_adapter.rs",
  "crates/modules/rustok-auth/admin/src/model.rs",
  "crates/modules/rustok-auth/admin/src/transport/mod.rs",
  "crates/modules/rustok-auth/admin/src/transport/native_server_adapter.rs",
  "crates/modules/rustok-auth/admin/src/ui/oauth_apps.rs",
  "apps/admin/src/features/installer/mod.rs",
  "apps/admin/src/features/installer/model.rs",
  "apps/admin/src/features/installer/transport/mod.rs",
  "crates/modules/rustok-cache/admin/src/core.rs",
  "crates/modules/rustok-cache/admin/src/model.rs",
  "crates/modules/rustok-cache/admin/src/transport.rs",
  "apps/admin/src/features/dashboard/mod.rs",
  "apps/admin/src/features/dashboard/model.rs",
  "apps/admin/src/features/dashboard/transport/mod.rs",
  "apps/admin/src/features/dashboard/transport/native_server_adapter.rs",
  "crates/modules/rustok-email/admin/src/lib.rs",
  "crates/modules/rustok-email/admin/src/model.rs",
  "crates/modules/rustok-email/admin/src/transport/mod.rs",
  "crates/modules/rustok-email/admin/src/transport/native_server_adapter.rs",
  "apps/admin/src/features/modules/mod.rs",
  "apps/admin/src/features/modules/transport/mod.rs",
  "apps/admin/src/features/modules/transport/client.rs",
  "apps/admin/src/features/modules/transport/native_server_adapter.rs",
  "apps/admin/build.rs",
  "apps/admin/docs/README.md",
  "apps/storefront/docs/README.md",
  "apps/next-admin/docs/README.md",
  "apps/next-admin/README.md",
  "apps/next-admin/docs/implementation-plan.md",
  "apps/next-admin/packages/blog/src/index.ts",
  "apps/next-admin/packages/cache/src/index.ts",
  "apps/next-admin/packages/commerce/src/index.ts",
  "apps/next-admin/packages/email/src/index.ts",
  "apps/next-admin/packages/events/src/index.ts",
  "apps/next-admin/packages/rbac/src/index.ts",
  "apps/next-admin/packages/rustok-product/src/index.ts",
  "apps/next-admin/packages/workflow/src/index.ts",
  "apps/next-admin/src/shared/api/modules.ts",
  "apps/next-admin/packages/auth/src/oauth-apps/api.ts",
  "apps/next-admin/packages/auth/src/register.ts",
  "apps/next-admin/src/shared/api/index.ts",
  "apps/next-admin/src/modules/index.ts",
  "apps/next-frontend/docs/README.md",
  "apps/next-frontend/docs/implementation-plan.md",
  "apps/next-frontend/packages/rustok-blog/src/index.tsx",
  "apps/next-frontend/packages/rustok-blog/src/api/posts.ts",
  "apps/next-frontend/packages/rustok-product/src/index.tsx",
  "apps/next-frontend/packages/search/src/index.tsx",
  "apps/next-frontend/packages/search/src/api.ts",
  "apps/next-frontend/src/modules/index.ts",
  "apps/next-frontend/src/modules/registry.ts",
  "apps/next-frontend/src/shared/lib/graphql.ts",
];

for (const doc of docs) assertExists(doc);

const uiReadme = readRepo("docs/UI/README.md");
const frontendPlan = readRepo(
  "docs/verification/platform-frontend-surfaces-verification-plan.md",
);
const adminShellCore = readRepo("apps/admin/src/widgets/app_shell/core.rs");
const adminSidebar = readRepo("apps/admin/src/widgets/app_shell/sidebar.rs");
const storefrontHeaderCore = readRepo(
  "apps/storefront/src/widgets/header/core.rs",
);
const storefrontHeader = readRepo("apps/storefront/src/widgets/header/mod.rs");
const storefrontEnabledModulesContext = readRepo(
  "apps/storefront/src/shared/context/enabled_modules.rs",
);
const storefrontEnabledModulesAdapter = readRepo(
  "apps/storefront/src/shared/context/enabled_modules_native_server_adapter.rs",
);
const storefrontCanonicalRouteContext = readRepo(
  "apps/storefront/src/shared/context/canonical_route.rs",
);
const storefrontCanonicalRouteAdapter = readRepo(
  "apps/storefront/src/shared/context/canonical_route_native_server_adapter.rs",
);
const storefrontSeoPageContext = readRepo(
  "apps/storefront/src/shared/context/seo_page_context.rs",
);
const storefrontSeoPageContextAdapter = readRepo(
  "apps/storefront/src/shared/context/seo_page_context_native_server_adapter.rs",
);
const adminWorkflowMod = readRepo("crates/modules/rustok-workflow/admin/src/lib.rs");
const adminWorkflowModel = readRepo(
  "crates/modules/rustok-workflow/admin/src/model.rs",
);
const adminWorkflowTransport = readRepo(
  "crates/modules/rustok-workflow/admin/src/transport/mod.rs",
);
const adminWorkflowGraphqlAdapter = readRepo(
  "crates/modules/rustok-workflow/admin/src/transport/graphql_adapter.rs",
);
const adminWorkflowNativeAdapter = readRepo(
  "crates/modules/rustok-workflow/admin/src/transport/native_server_adapter.rs",
);
const authAdminPath = "crates/modules/rustok-auth/admin/src";
const authAdminModel = readRepo(`${authAdminPath}/model.rs`);
const authAdminTransport = readRepo(`${authAdminPath}/transport/mod.rs`);
const authAdminNativeAdapter = readRepo(`${authAdminPath}/transport/native_server_adapter.rs`);
const authAdminOauthUi = readRepo(`${authAdminPath}/ui/oauth_apps.rs`);
const adminInstallerMod = readRepo("apps/admin/src/features/installer/mod.rs");
const adminInstallerModel = readRepo(
  "apps/admin/src/features/installer/model.rs",
);
const adminInstallerTransport = readRepo(
  "apps/admin/src/features/installer/transport/mod.rs",
);
const cacheAdminModel = readRepo(
  "crates/modules/rustok-cache/admin/src/model.rs",
);
const cacheAdminTransport = readRepo(
  "crates/modules/rustok-cache/admin/src/transport.rs",
);
const adminDashboardMod = readRepo("apps/admin/src/features/dashboard/mod.rs");
const adminDashboardModel = readRepo(
  "apps/admin/src/features/dashboard/model.rs",
);
const adminDashboardTransport = readRepo(
  "apps/admin/src/features/dashboard/transport/mod.rs",
);
const adminDashboardNativeAdapter = readRepo(
  "apps/admin/src/features/dashboard/transport/native_server_adapter.rs",
);
const adminDashboardPage = readRepo("apps/admin/src/pages/dashboard.rs");
const adminEmailMod = readRepo("crates/modules/rustok-email/admin/src/lib.rs");
const adminEmailModel = readRepo("crates/modules/rustok-email/admin/src/model.rs");
const adminEmailTransport = readRepo(
  "crates/modules/rustok-email/admin/src/transport/mod.rs",
);
const adminEmailNativeAdapter = readRepo(
  "crates/modules/rustok-email/admin/src/transport/native_server_adapter.rs",
);
const adminEmailGraphqlAdapter = readRepo(
  "crates/modules/rustok-email/admin/src/transport/graphql_adapter.rs",
);
const adminEmailPage = readRepo("crates/modules/rustok-email/admin/src/ui/leptos.rs");
const adminInstallerPage = readRepo("apps/admin/src/pages/installer.rs");
const adminModulesMod = readRepo("apps/admin/src/features/modules/mod.rs");
const adminModulesTransport = readRepo(
  "apps/admin/src/features/modules/transport/mod.rs",
);
const adminModulesTransportClient = readRepo(
  "apps/admin/src/features/modules/transport/client.rs",
);
const adminModulesNativeAdapter = readRepo(
  "apps/admin/src/features/modules/transport/native_server_adapter.rs",
);
const adminBuild = readRepo("apps/admin/build.rs");
const adminDocs = readRepo("apps/admin/docs/README.md");
const storefrontDocs = readRepo("apps/storefront/docs/README.md");
const nextAdminDocs = readRepo("apps/next-admin/docs/README.md");
const nextAdminReadme = readRepo("apps/next-admin/README.md");
const nextAdminPlan = readRepo("apps/next-admin/docs/implementation-plan.md");
const nextAdminPackageEntrypoints = [
  "apps/next-admin/packages/blog/src/index.ts",
  "apps/next-admin/packages/cache/src/index.ts",
  "apps/next-admin/packages/commerce/src/index.ts",
  "apps/next-admin/packages/email/src/index.ts",
  "apps/next-admin/packages/events/src/index.ts",
  "apps/next-admin/packages/rbac/src/index.ts",
  "apps/next-admin/packages/rustok-product/src/index.ts",
  "apps/next-admin/packages/workflow/src/index.ts",
].map((relativePath) => [relativePath, readRepo(relativePath)]);
const nextAdminSharedApiIndex = readRepo(
  "apps/next-admin/src/shared/api/index.ts",
);
const nextAdminModulesIndex = readRepo("apps/next-admin/src/modules/index.ts");
const nextFrontendDocs = readRepo("apps/next-frontend/docs/README.md");
const nextFrontendPlan = readRepo(
  "apps/next-frontend/docs/implementation-plan.md",
);
const nextFrontendBlogEntrypoint = readRepo(
  "apps/next-frontend/packages/rustok-blog/src/index.tsx",
);
const nextFrontendBlogPosts = readRepo(
  "apps/next-frontend/packages/rustok-blog/src/api/posts.ts",
);
const nextFrontendProductPackage = readRepo(
  "apps/next-frontend/packages/rustok-product/src/index.tsx",
);
const nextFrontendSearchApi = readRepo(
  "apps/next-frontend/packages/search/src/api.ts",
);
const nextFrontendModulesIndex = readRepo(
  "apps/next-frontend/src/modules/index.ts",
);
const nextFrontendRegistry = readRepo(
  "apps/next-frontend/src/modules/registry.ts",
);

assertContains(
  uiReadme,
  "## FFA Status for Leptos Hosts",
  "docs/UI/README.md: must explicitly document Leptos host FFA status",
);
assertContains(
  uiReadme,
  "Leptos hosts only",
  "docs/UI/README.md: must scope FFA host status to Leptos hosts",
);
assertContains(
  uiReadme,
  "do not receive a module FFA status",
  "docs/UI/README.md: must state host apps do not receive module FFA status",
);

for (const [label, text] of [
  ["frontend plan", frontendPlan],
  ["apps/admin docs", adminDocs],
  ["apps/storefront docs", storefrontDocs],
]) {
  assertContains(
    text,
    "FFA-compatible composition host",
    `${label}: must use the shared frontend-host FFA classification`,
  );
}

assertNotContains(
  nextAdminDocs,
  "FFA-compatible composition host",
  "apps/next-admin docs: Next.js host must not be classified as an FFA-compatible composition host",
);
assertContains(
  nextAdminDocs,
  "Next.js composition host",
  "apps/next-admin docs: must describe the package-ownership composition model",
);

for (const [label, text] of [
  ["apps/next-admin README.md", nextAdminReadme],
  ["apps/next-admin docs/README.md", nextAdminDocs],
  ["apps/next-admin docs/implementation-plan.md", nextAdminPlan],
]) {
  assertContains(
    text,
    "packages/*",
    `${label}: Next admin documentation must describe package-owned module surfaces`,
  );
  assertNotContains(
    text,
    "legacy import paths",
    `${label}: Next admin documentation must not allow legacy import paths`,
  );
  assertNotContains(
    text,
    "temporary compatibility",
    `${label}: Next admin documentation must not describe temporary compatibility layers for package imports`,
  );
}

for (const [relativePath, source] of nextAdminPackageEntrypoints) {
  assertNotContains(
    source,
    "../../../src/features",
    `${relativePath}: package entrypoint must not re-export host src/features`,
  );
  assertNotContains(
    source,
    /from ['"]\.\.\/\.\.\/\.\.\/src\//,
    `${relativePath}: package entrypoint must use host aliases instead of relative src imports`,
  );
}

assertMissing(
  "apps/next-admin/src/features/modules/api.ts",
  "apps/next-admin/src/features/modules/api.ts: module management GraphQL contract belongs in src/shared/api/modules.ts",
);
for (const feature of ["auth", "oauth-apps", "profile", "users"]) {
  assertMissing(
    `apps/next-admin/src/features/${feature}`,
    `apps/next-admin: ${feature} UI must stay in the Auth owner package`,
  );
}
assertMissing(
  "apps/next-admin/src/shared/api/oauth-apps.ts",
  "apps/next-admin: OAuth app GraphQL contract belongs in the Auth package",
);
assertContains(
  nextAdminSharedApiIndex,
  "export * from './modules';",
  "apps/next-admin/src/shared/api/index.ts: module management API must be exported from shared API",
);

// Module registration goes through the module-owned npm package entrypoints
// (`file:`-linked `@rustok/*-admin` packages), not through relative
// `../../packages/*/src` paths into package internals.
for (const packageImport of [
  "@rustok/auth-admin/register",
  "@rustok/brand-admin/register",
  "@rustok/product-bundles-admin/register",
  "@rustok/product-relations-admin/register",
  "@rustok/blog-admin",
  "@rustok/cache-admin",
  "@rustok/commerce-admin",
  "@rustok/email-admin",
  "@rustok/events-admin",
  "@rustok/forum-admin",
  "@rustok/iggy-connector-admin",
  "@rustok/rbac-admin",
  "@rustok/product-admin",
  "@rustok/seo-admin/register",
  "@rustok/translation-admin",
  "@rustok/workflow-admin",
]) {
  assertContains(
    nextAdminModulesIndex,
    packageImport,
    `apps/next-admin/src/modules/index.ts: missing package registry import ${packageImport}`,
  );
}

for (const [route, pkg, slug] of [
  ["brands", "brand", "brand"],
  ["bundles", "product-bundles", "product_bundles"],
  ["product-relations", "product-relations", "product_relations"],
]) {
  const page = `apps/next-admin/src/app/dashboard/${route}/page.tsx`;
  const layout = `apps/next-admin/src/app/dashboard/${route}/layout.tsx`;
  assertContains(readRepo(page), `@rustok/${pkg}-admin`, `${page}: mount its owner package`);
  assertContains(readRepo(layout), `slug='${slug}'`, `${layout}: use its owner enablement guard`);
}
for (const route of ["brands", "bundles"]) {
  const retired = `apps/next-admin/src/app/dashboard/product/${route}/page.tsx`;
  assertMissing(retired, `${retired}: duplicated Product-hosted Catalog page`);
}

assertNotContains(
  nextAdminModulesIndex,
  "../../packages/",
  "apps/next-admin/src/modules/index.ts: module registry must import @rustok/*-admin package entrypoints, not relative packages/*/src paths",
);

for (const [label, text] of [
  ["apps/next-frontend docs/README.md", nextFrontendDocs],
  ["apps/next-frontend docs/implementation-plan.md", nextFrontendPlan],
]) {
  assertContains(
    text,
    "packages/rustok-blog",
    `${label}: must describe the blog-owned Next storefront package`,
  );
}

assertContains(
  nextFrontendModulesIndex,
  "../../packages/rustok-blog/src",
  "apps/next-frontend/src/modules/index.ts: must register the blog-owned package",
);
assertContains(
  nextFrontendBlogEntrypoint,
  'from "@/modules/registry"',
  "apps/next-frontend/packages/rustok-blog/src/index.tsx: must use the host registry alias",
);
assertNotContains(
  nextFrontendBlogEntrypoint,
  "src/features",
  "apps/next-frontend/packages/rustok-blog/src/index.tsx: package must not re-export a host feature",
);
assertContains(
  nextFrontendBlogPosts,
  'import type { storefrontGraphql } from "@/shared/lib/graphql"',
  "apps/next-frontend/packages/rustok-blog/src/api/posts.ts: blog transport must consume the shared GraphQL executor contract",
);
assertContains(
  nextFrontendRegistry,
  "graphql: typeof storefrontGraphql;",
  "apps/next-frontend/src/modules/registry.ts: host must pass the shared GraphQL executor to package surfaces",
);

for (const [relativePath, source] of [
  [
    "apps/next-frontend/packages/rustok-blog/src/api/posts.ts",
    nextFrontendBlogPosts,
  ],
  [
    "apps/next-frontend/packages/rustok-product/src/api/products.ts",
    readRepo("apps/next-frontend/packages/rustok-product/src/api/products.ts"),
  ],
  [
    "apps/next-frontend/packages/search/src/api.ts",
    nextFrontendSearchApi,
  ],
]) {
  assertContains(
    source,
    /import type \{ storefrontGraphql \} from ['"]@\/shared\/lib\/graphql['"]/,
    `${relativePath}: package must consume the shared GraphQL executor contract`,
  );
  assertNotContains(
    source,
    "StorefrontGraphqlOptions",
    `${relativePath}: package must not duplicate the shared GraphQL options contract`,
  );
  assertNotContains(
    source,
    "StorefrontGraphqlResponse",
    `${relativePath}: package must not duplicate the shared GraphQL response contract`,
  );
}

for (const [relativePath, description] of [
  [
    "apps/next-frontend/src/features/blog/index.tsx",
    "apps/next-frontend/src/features/blog/index.tsx: blog UI belongs in packages/rustok-blog",
  ],
  [
    "apps/next-frontend/src/features/blog/api/posts.ts",
    "apps/next-frontend/src/features/blog/api/posts.ts: blog transport belongs in packages/rustok-blog",
  ],
  [
    "apps/next-frontend/src/lib/graphql.ts",
    "apps/next-frontend/src/lib/graphql.ts: duplicate host GraphQL client must stay removed",
  ],
]) {
  assertMissing(relativePath, description);
}

assertContains(
  frontendPlan,
  "verify:frontend:host-ffa-contract",
  "frontend verification plan: must include the frontend host FFA gate",
);

for (const marker of [
  "leptos::",
  "leptos_",
  "leptos_router",
  "#[component]",
  "#[server]",
  "IntoView",
]) {
  if (adminShellCore.includes(marker)) {
    fail(
      `apps/admin/src/widgets/app_shell/core.rs: host core must stay Leptos-free (${marker})`,
    );
  }
  if (storefrontHeaderCore.includes(marker)) {
    fail(
      `apps/storefront/src/widgets/header/core.rs: host core must stay Leptos-free (${marker})`,
    );
  }
}

for (const marker of [
  "build_module_nav_groups",
  "href_is_active",
  "module_group_icon",
]) {
  assertContains(
    adminShellCore,
    marker,
    `apps/admin/src/widgets/app_shell/core.rs: missing host navigation core helper ${marker}`,
  );
  assertContains(
    adminSidebar,
    marker,
    `apps/admin/src/widgets/app_shell/sidebar.rs: Leptos adapter must consume core helper ${marker}`,
  );
}

assertContains(
  adminSidebar,
  "use crate::app::providers::enabled_modules::use_enabled_modules;",
  "apps/admin: sidebar must use the host's owner-issued enabled-module provider",
);
assertContains(
  adminSidebar,
  /\blet\s+enabled_modules\s*=\s*use_enabled_modules\(\s*\)\s*;/,
  "apps/admin: sidebar must obtain the enabled modules from that provider",
);
assertContains(
  adminSidebar,
  /\bcomponents_for_slot\s*\(\s*AdminSlot::NavItem\s*,\s*Some\s*\(\s*&enabled_modules\.get\(\s*\)\s*\)\s*,?\s*\)/,
  "apps/admin: sidebar contributions must use the owner-issued enabled module set",
);
assertNotContains(
  adminSidebar,
  /\bcomponents_for_slot\s*\(\s*AdminSlot::NavItem\s*,\s*None\b/,
  "apps/admin: sidebar contributions must not bypass the enabled-module filter",
);

assertContains(
  storefrontHeaderCore,
  "build_header_links",
  "apps/storefront/src/widgets/header/core.rs: missing storefront header link core helper",
);
const adminHeader = readRepo("apps/admin/src/widgets/app_shell/header.rs");
for (const [path, source, marker] of [
  ["apps/admin/src/widgets/app_shell/header.rs", adminHeader, "module_shell_links"],
  ["apps/admin/src/widgets/app_shell/sidebar.rs", adminSidebar, "visible_shell_links"],
]) {
  assertContains(source, marker, `${path}: consume owner-registered shell links`);
  for (const route of ["/users", "/apps", "/profile", "/security"]) {
    assertNotContains(source, `"${route}"`, `${path}: Auth owns ${route} navigation metadata`);
  }
}
assertContains(
  adminHeader,
  "UiTransportPath::NativeServer",
  "apps/admin/src/widgets/app_shell/header.rs: global search must select the native transport path",
);
assertContains(
  adminHeader,
  "UiTransportPath::Graphql",
  "apps/admin/src/widgets/app_shell/header.rs: global search must keep the GraphQL transport path",
);
assertNotContains(
  adminHeader,
  "Err(_) => request",
  "apps/admin/src/widgets/app_shell/header.rs: global search must not fall back from native to GraphQL",
);
assertContains(
  storefrontHeader,
  "build_header_links",
  "apps/storefront/src/widgets/header/mod.rs: Leptos adapter must consume storefront header core helper",
);

for (const [contextPath, contextSource, adapterPath, adapterSource] of [
  [
    "apps/storefront/src/shared/context/enabled_modules.rs",
    storefrontEnabledModulesContext,
    "apps/storefront/src/shared/context/enabled_modules_native_server_adapter.rs",
    storefrontEnabledModulesAdapter,
  ],
  [
    "apps/storefront/src/shared/context/canonical_route.rs",
    storefrontCanonicalRouteContext,
    "apps/storefront/src/shared/context/canonical_route_native_server_adapter.rs",
    storefrontCanonicalRouteAdapter,
  ],
  [
    "apps/storefront/src/shared/context/seo_page_context.rs",
    storefrontSeoPageContext,
    "apps/storefront/src/shared/context/seo_page_context_native_server_adapter.rs",
    storefrontSeoPageContextAdapter,
  ],
]) {
  assertContains(
    contextSource,
    "UiTransportPath",
    `${contextPath}: context must select its transport path`,
  );
  assertNotContains(
    contextSource,
    "#[server",
    `${contextPath}: server functions belong in its native adapter`,
  );
  assertContains(
    adapterSource,
    "#[server",
    `${adapterPath}: native adapter must own its server function`,
  );
}

assertMissing(
  "apps/storefront/src/shared/context/native_server_adapter.rs",
  "apps/storefront/src/shared/context/native_server_adapter.rs: aggregate context adapter must stay removed",
);
assertContains(
  storefrontEnabledModulesAdapter,
  "storefront/list-enabled-modules",
  "storefront enabled-modules adapter must own its server endpoint",
);
assertContains(
  storefrontCanonicalRouteAdapter,
  "storefront/resolve-canonical-route",
  "storefront canonical-route adapter must own its server endpoint",
);
assertContains(
  storefrontSeoPageContextAdapter,
  "storefront/seo-page-context",
  "storefront SEO adapter must own its server endpoint",
);

assertMissing(
  "apps/admin/src/features/workflow/api.rs",
  "apps/admin/src/features/workflow/api.rs: removed workflow api facade must stay removed",
);
assertMissing(
  "apps/admin/src/features/workflow/mod.rs",
  "apps/admin/src/features/workflow/mod.rs: workflow host feature moved to rustok-workflow-admin and must stay removed",
);
assertContains(
  adminWorkflowMod,
  "mod model;",
  "crates/modules/rustok-workflow/admin/src/lib.rs: workflow package must wire model",
);
assertContains(
  adminWorkflowMod,
  "mod transport;",
  "crates/modules/rustok-workflow/admin/src/lib.rs: workflow package must wire transport facade",
);
assertNotContains(
  adminWorkflowMod,
  "mod api;",
  "crates/modules/rustok-workflow/admin/src/lib.rs: workflow package must not wire api facade",
);

for (const marker of ["leptos::", "leptos_", "#[component]", "#[server]"]) {
  assertNotContains(
    adminWorkflowModel,
    marker,
    `apps/admin/src/features/workflow/model.rs: workflow model must stay framework/server-function free (${marker})`,
  );
}

assertContains(
  adminWorkflowTransport,
  "mod graphql_adapter;",
  "apps/admin/src/features/workflow/transport/mod.rs: workflow transport facade must wire GraphQL adapter",
);
assertContains(
  adminWorkflowTransport,
  "mod native_server_adapter;",
  "apps/admin/src/features/workflow/transport/mod.rs: workflow transport facade must wire native server adapter",
);
assertContains(
  adminWorkflowTransport,
  "UiTransportPath::NativeServer",
  "apps/admin/src/features/workflow/transport/mod.rs: workflow transport facade must select native path",
);
assertContains(
  adminWorkflowTransport,
  "UiTransportPath::Graphql",
  "apps/admin/src/features/workflow/transport/mod.rs: workflow transport facade must keep GraphQL selected path",
);
assertNotContains(
  adminWorkflowTransport,
  "#[server",
  "apps/admin/src/features/workflow/transport/mod.rs: server functions belong in native_server_adapter.rs",
);
assertContains(
  adminWorkflowNativeAdapter,
  "#[server",
  "apps/admin/src/features/workflow/transport/native_server_adapter.rs: native adapter must own server-function endpoints",
);
assertNotContains(
  adminWorkflowGraphqlAdapter,
  "#[server",
  "apps/admin/src/features/workflow/transport/graphql_adapter.rs: GraphQL adapter must not contain server-function endpoints",
);

assertMissing(
  "apps/admin/src/pages/workflow_detail.rs",
  "apps/admin/src/pages/workflow_detail.rs: workflow host page moved to rustok-workflow-admin and must stay removed",
);
assertMissing(
  "apps/admin/src/features/workflow/components/workflow_step_editor.rs",
  "apps/admin/src/features/workflow/components/workflow_step_editor.rs: workflow host component moved to rustok-workflow-admin and must stay removed",
);
assertMissing(
  "apps/admin/src/features/workflow/components/version_history.rs",
  "apps/admin/src/features/workflow/components/version_history.rs: workflow host component moved to rustok-workflow-admin and must stay removed",
);

const workflowPackageCallers = [
  "crates/modules/rustok-workflow/admin/src/ui/leptos.rs",
].map((relativePath) => [relativePath, readRepo(relativePath)]);

for (const [relativePath, source] of workflowPackageCallers) {
  assertContains(
    source,
    /use crate::transport;/,
    `${relativePath}: workflow caller must use the transport facade`,
  );
  assertNotContains(
    source,
    "workflow::api",
    `${relativePath}: workflow caller must not use the removed api facade`,
  );
  assertNotContains(
    source,
    "native_server_adapter::",
    `${relativePath}: workflow caller must not call native adapter directly`,
  );
  assertNotContains(
    source,
    "graphql_adapter::",
    `${relativePath}: workflow caller must not call GraphQL adapter directly`,
  );
}

assertMissing(
  "apps/admin/src/pages/workflows.rs",
  "apps/admin/src/pages/workflows.rs: owner-owned workflow overview must not be restored in the host",
);
assertMissing(
  "apps/admin/src/features/workflow/components/template_gallery.rs",
  "apps/admin/src/features/workflow/components/template_gallery.rs: owner-owned workflow templates must not be restored in the host",
);

assertMissing(
  "apps/admin/src/features/oauth_apps",
  "OAuth application UI and transports must stay in the Auth owner package",
);
assertContains(
  readRepo("apps/admin/src/app/router.rs"),
  /use rustok_auth_admin::\{[^}]*\bOAuthAppsPage\b[^}]*\};/,
  "Admin must mount the Auth owner's OAuth application page",
);

for (const marker of ["leptos::", "leptos_", "#[component]", "#[server]"]) {
  assertNotContains(
    authAdminModel,
    marker,
    `${authAdminPath}/model.rs: Auth model must stay framework/server-function free (${marker})`,
  );
}

const oauthListFacade = authAdminTransport.match(
  /pub async fn list_oauth_apps\([\s\S]*?^\}/m,
)?.[0] ?? "";
assertContains(
  oauthListFacade,
  /UiTransportPath::NativeServer\s*=>\s*native_server_adapter::list_oauth_apps_native/,
  "Auth OAuth list must resolve the native transport through the facade",
);
assertContains(
  oauthListFacade,
  /UiTransportPath::Graphql\s*=>\s*list_oauth_apps_graphql/,
  "Auth OAuth list must resolve the GraphQL transport through the facade",
);
assertContains(
  authAdminNativeAdapter,
  /#\[server\([^\n]*"admin\/list-oauth-apps"[^\n]*\)\]\s*pub async fn list_oauth_apps_native/,
  "Auth's native adapter must own the OAuth list endpoint",
);
assertNotContains(authAdminTransport, "#[server", "Auth server functions belong in the native adapter");
assertContains(
  authAdminOauthUi,
  /use crate::transport::\{[^}]*\blist_oauth_apps\b[^}]*\};/,
  "Auth OAuth UI must use the transport facade",
);
for (const marker of ["native_server_adapter::", "graphql_adapter::", "crate::shared::api::request"]) {
  assertNotContains(authAdminOauthUi, marker, `Auth OAuth UI bypasses the transport facade (${marker})`);
}

assertMissing(
  "apps/admin/src/features/installer/api.rs",
  "apps/admin/src/features/installer/api.rs: removed installer api facade must stay removed",
);
assertContains(
  adminInstallerMod,
  "pub mod model;",
  "apps/admin/src/features/installer/mod.rs: installer host feature must wire model",
);
assertContains(
  adminInstallerMod,
  "pub mod transport;",
  "apps/admin/src/features/installer/mod.rs: installer host feature must wire transport facade",
);
assertNotContains(
  adminInstallerMod,
  "pub mod api;",
  "apps/admin/src/features/installer/mod.rs: installer host feature must not wire api facade",
);

for (const marker of ["leptos::", "leptos_", "#[component]", "#[server]"]) {
  assertNotContains(
    adminInstallerModel,
    marker,
    `apps/admin/src/features/installer/model.rs: installer model must stay framework/server-function free (${marker})`,
  );
  assertNotContains(
    adminInstallerTransport,
    marker,
    `apps/admin/src/features/installer/transport/mod.rs: installer transport must stay framework/server-function free (${marker})`,
  );
}

for (const endpoint of [
  "/api/install/status",
  "/api/install/preflight",
  "/api/install/apply",
  "/api/install/jobs/{job_id}",
  "/api/install/sessions/{session_id}/receipts",
]) {
  assertContains(
    adminInstallerTransport,
    endpoint,
    `apps/admin/src/features/installer/transport/mod.rs: installer transport must own ${endpoint}`,
  );
  assertNotContains(
    adminInstallerPage,
    endpoint,
    `apps/admin/src/pages/installer.rs: installer page must not own raw endpoint ${endpoint}`,
  );
}

assertContains(
  adminInstallerPage,
  /installer::(?:transport|\{[\s\S]*transport)/,
  "apps/admin/src/pages/installer.rs: installer page must use the transport facade",
);
for (const marker of [
  "installer::api",
  "features::installer::api",
  "reqwest::Client",
  "api_base_url",
  "extract_http_error",
]) {
  assertNotContains(
    adminInstallerPage,
    marker,
    `apps/admin/src/pages/installer.rs: installer page must not use raw installer API wiring (${marker})`,
  );
}

assertMissing(
  "apps/admin/src/features/cache/mod.rs",
  "apps/admin/src/features/cache/mod.rs: cache host feature moved to rustok-cache-admin and must stay removed",
);
assertMissing(
  "apps/admin/src/features/cache/model.rs",
  "apps/admin/src/features/cache/model.rs: cache host feature moved to rustok-cache-admin and must stay removed",
);
assertMissing(
  "apps/admin/src/features/cache/transport/mod.rs",
  "apps/admin/src/features/cache/transport/mod.rs: cache host feature moved to rustok-cache-admin and must stay removed",
);
assertMissing(
  "apps/admin/src/features/cache/transport/native_server_adapter.rs",
  "apps/admin/src/features/cache/transport/native_server_adapter.rs: cache host feature moved to rustok-cache-admin and must stay removed",
);
assertMissing(
  "apps/admin/src/pages/cache.rs",
  "apps/admin/src/pages/cache.rs: cache host page moved to rustok-cache-admin and must stay removed",
);
for (const marker of ["leptos::", "leptos_", "#[component]", "#[server]"]) {
  assertNotContains(
    cacheAdminModel,
    marker,
    `crates/modules/rustok-cache/admin/src/model.rs: cache model must stay framework/server-function free (${marker})`,
  );
}
assertContains(
  cacheAdminTransport,
  "UiTransportPath::NativeServer",
  "crates/modules/rustok-cache/admin/src/transport.rs: cache transport must select the native path",
);
assertContains(
  cacheAdminTransport,
  "UiTransportPath::Graphql",
  "crates/modules/rustok-cache/admin/src/transport.rs: cache transport must keep the GraphQL path",
);
assertContains(
  cacheAdminTransport,
  "#[server",
  "crates/modules/rustok-cache/admin/src/transport.rs: native adapter must own server-function endpoints",
);

assertContains(
  adminDashboardMod,
  "pub mod model;",
  "apps/admin/src/features/dashboard/mod.rs: dashboard host feature must wire a model",
);
assertContains(
  adminDashboardMod,
  "pub mod transport;",
  "apps/admin/src/features/dashboard/mod.rs: dashboard host feature must wire a transport facade",
);
for (const marker of ["leptos::", "leptos_", "#[component]", "#[server]"]) {
  assertNotContains(
    adminDashboardModel,
    marker,
    `apps/admin/src/features/dashboard/model.rs: dashboard model must stay framework/server-function free (${marker})`,
  );
}
assertContains(
  adminDashboardTransport,
  "UiTransportPath::NativeServer",
  "apps/admin/src/features/dashboard/transport/mod.rs: dashboard transport must select the native path",
);
assertContains(
  adminDashboardTransport,
  "UiTransportPath::Graphql",
  "apps/admin/src/features/dashboard/transport/mod.rs: dashboard transport must keep the GraphQL path",
);
assertContains(
  adminDashboardNativeAdapter,
  "#[server",
  "apps/admin/src/features/dashboard/transport/native_server_adapter.rs: native adapter must own server-function endpoints",
);
for (const marker of [
  "transport::fetch_dashboard_stats",
  "transport::fetch_recent_activity",
]) {
  assertContains(
    adminDashboardPage,
    marker,
    `apps/admin/src/pages/dashboard.rs: dashboard page must use ${marker}`,
  );
}
for (const marker of [
  "DASHBOARD_STATS_QUERY",
  "RECENT_ACTIVITY_QUERY",
  "load_period_count_snapshot",
  "load_order_stats_snapshot",
  "load_recent_activity",
]) {
  assertNotContains(
    adminDashboardPage,
    marker,
    `apps/admin/src/pages/dashboard.rs: dashboard page must not own raw transport/runtime helpers (${marker})`,
  );
}

assertMissing("apps/admin/src/features/email", "Email settings must stay out of host features");
assertMissing("apps/admin/src/pages/email_settings.rs", "Email settings UI must stay in its owner package");
assertContains(
  adminEmailMod,
  "mod model;",
  "crates/modules/rustok-email/admin/src/lib.rs: email owner package must wire a model",
);
assertContains(
  adminEmailMod,
  "mod transport;",
  "crates/modules/rustok-email/admin/src/lib.rs: email owner package must wire a transport facade",
);
for (const marker of ["leptos::", "leptos_", "#[component]", "#[server]"]) {
  assertNotContains(
    adminEmailModel,
    marker,
    `crates/modules/rustok-email/admin/src/model.rs: email model must stay framework/server-function free (${marker})`,
  );
}
assertContains(
  adminEmailTransport,
  "UiTransportPath::NativeServer",
  "crates/modules/rustok-email/admin/src/transport/mod.rs: email transport must select the native read path",
);
assertContains(
  adminEmailTransport,
  "UiTransportPath::Graphql",
  "crates/modules/rustok-email/admin/src/transport/mod.rs: email transport must keep the GraphQL read path",
);
assertNotContains(
  adminEmailTransport,
  "#[server",
  "crates/modules/rustok-email/admin/src/transport/mod.rs: server functions belong in native_server_adapter.rs",
);
assertContains(
  adminEmailNativeAdapter,
  "#[server",
  "crates/modules/rustok-email/admin/src/transport/native_server_adapter.rs: native adapter must own server-function endpoints",
);
// Email exposes the active deployment configuration, not a tenant settings editor.
assertContains(
  adminEmailPage,
  "transport::read",
  "crates/modules/rustok-email/admin/src/ui/leptos.rs: email page must read through its transport facade",
);
assertContains(
  adminEmailNativeAdapter,
  /\bowner\s*\.0\s*\.read\s*\(\s*auth\.tenant_id\s*\)/,
  "crates/modules/rustok-email/admin: native email settings must read from the owner for the authorized tenant",
);
assertContains(
  adminEmailGraphqlAdapter,
  "query EmailAdminSettings { platformSettings(",
  "crates/modules/rustok-email/admin: GraphQL email settings must read the deployment projection",
);
for (const marker of [
  "PLATFORM_SETTINGS_QUERY",
  "native_server_adapter::email_settings_native",
  /\btransport::(?:write|save|update)\s*\(/,
]) {
  assertNotContains(
    adminEmailPage,
    marker,
    `crates/modules/rustok-email/admin/src/ui/leptos.rs: email page must stay on the read-only transport facade (${marker})`,
  );
}
for (const source of [adminEmailPage, adminEmailTransport, adminEmailNativeAdapter, adminEmailGraphqlAdapter]) {
  assertNotContains(
    source,
    /\b(?:updatePlatformSettings|UPDATE_PLATFORM_SETTINGS_MUTATION|email_settings_write_native)\b/,
    "crates/modules/rustok-email/admin: deployment settings must not offer tenant writes",
  );
}

assertMissing(
  "apps/admin/src/features/modules/api",
  "apps/admin/src/features/modules/api: modules host boundary must be named transport",
);
assertMissing(
  "apps/admin/src/features/modules/api.rs.bak",
  "apps/admin/src/features/modules/api.rs.bak: backup source artifact must stay removed",
);
assertContains(
  adminModulesMod,
  "pub mod transport;",
  "apps/admin/src/features/modules/mod.rs: modules host feature must wire transport boundary",
);
assertNotContains(
  adminModulesMod,
  "pub mod api;",
  "apps/admin/src/features/modules/mod.rs: modules host feature must not wire api boundary",
);
assertContains(
  adminModulesTransport,
  "pub mod client;",
  "apps/admin/src/features/modules/transport/mod.rs: modules transport must expose client helpers",
);
assertContains(
  adminModulesTransport,
  "pub mod native_server_adapter;",
  "apps/admin/src/features/modules/transport/mod.rs: modules transport must expose native server-function adapter",
);
assertContains(
  adminModulesTransportClient,
  "UiTransportPath",
  "apps/admin/src/features/modules/transport/client.rs: modules transport client must keep selected transport path logic",
);
assertContains(
  adminModulesNativeAdapter,
  "#[server",
  "apps/admin/src/features/modules/transport/native_server_adapter.rs: modules native adapter must own server-function endpoints",
);
assertContains(
  adminBuild,
  "child_pages: Vec<AdminNestedPageContract>",
  "apps/admin/build.rs: admin module registry must read canonical child_pages metadata",
);
assertNotContains(
  adminBuild,
  'alias = "pages"',
  "apps/admin/build.rs: admin module registry must not accept provides.admin_ui.pages",
);

const modulesHostCallers = [
  "apps/admin/src/pages/modules.rs",
  "apps/admin/src/shared/context/enabled_modules.rs",
  "apps/admin/src/features/modules/components/modules_list.rs",
  "apps/admin/src/features/modules/components/module_detail_panel.rs",
  "apps/admin/src/features/modules/components/detail/governance.rs",
  "apps/admin/src/features/modules/components/detail/governance_form.rs",
].map((relativePath) => [relativePath, readRepo(relativePath)]);

for (const [relativePath, source] of modulesHostCallers) {
  assertContains(
    source,
    /modules::(?:transport|\{[\s\S]*transport)/,
    `${relativePath}: modules host caller must use the transport boundary`,
  );
  assertNotContains(
    source,
    "modules::api",
    `${relativePath}: modules host caller must not use the removed api boundary`,
  );
}

if (failures.length > 0) {
  console.error("Frontend host FFA contract verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("Frontend host FFA contract verification passed");

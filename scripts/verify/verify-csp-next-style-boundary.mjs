#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, "../..");
const registerPath = "docs/security/csp-next-style-exceptions.json";
const sourceRoots = ["apps/next-admin", "apps/next-frontend"];
const excludedDirectories = new Set([
  ".git",
  ".next",
  "coverage",
  "dist",
  "node_modules",
  "out",
]);
// Host and authored landing CSS now use same-origin external stylesheets.
const maxRegisteredFiles = 0;
const maxStyleAttributeSites = 0;
const maxRuntimeStyleElements = 0;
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

function collectNextSourceFiles(relativeRoot) {
  const absoluteRoot = path.join(repoRoot, relativeRoot);
  if (!fs.existsSync(absoluteRoot)) return [];

  const files = [];
  const stack = [absoluteRoot];
  while (stack.length > 0) {
    const current = stack.pop();
    for (const entry of fs.readdirSync(current, { withFileTypes: true })) {
      if (entry.isDirectory() && excludedDirectories.has(entry.name)) continue;
      const absolute = path.join(current, entry.name);
      if (entry.isDirectory()) {
        stack.push(absolute);
      } else if (entry.isFile() && /\.(?:jsx|tsx)$/.test(entry.name)) {
        files.push(normalized(path.relative(repoRoot, absolute)));
      }
    }
  }
  return files;
}

function occurrenceCount(source, expression) {
  return [...source.matchAll(expression)].length;
}

function styleAttributeCount(source) {
  let count = 0;
  for (const line of source.split(/\r?\n/)) {
    if (/^\s*(?:const|let|var|export)\s+/.test(line)) continue;
    if (/^\s*style\s*=\s*\{/.test(line)) {
      count += 1;
      continue;
    }
    count += [...line.matchAll(/<[^>\n]*\sstyle\s*=\s*\{/g)].length;
  }
  return count;
}

function runtimeStyleElementCount(source) {
  return occurrenceCount(source, /<style(?:\s|>)/g);
}

function domStyleWriteCount(source) {
  return occurrenceCount(source, /\.style(?:\.|\s*=)/g);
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
    if (source.includes(marker)) failures.push(`${file}: forbidden marker ${marker}`);
  }
  return source;
}

for (const [fixture, expectedStyleAttributes, expectedStyleElements, expectedDomWrites] of [
  ["const style = {};", 0, 0, 0],
  ["<div style={{ width: 10 }} />", 1, 0, 0],
  ["<div style={computedStyle} />", 1, 0, 0],
  ["<style>{css}</style>", 0, 1, 0],
  ["node.style.width = '1px';", 0, 0, 1],
]) {
  const actual = [
    styleAttributeCount(fixture),
    runtimeStyleElementCount(fixture),
    domStyleWriteCount(fixture),
  ];
  const expected = [expectedStyleAttributes, expectedStyleElements, expectedDomWrites];
  if (actual.some((value, index) => value !== expected[index])) {
    failures.push(
      `Next style parser fixture ${JSON.stringify(fixture)} expected ${expected.join("/")}, found ${actual.join("/")}`,
    );
  }
}

if (!exists(registerPath)) {
  console.error(`Next CSP style exception register is missing: ${registerPath}`);
  process.exit(1);
}

let register;
try {
  register = JSON.parse(read(registerPath));
} catch (error) {
  console.error(`Next CSP style exception register is invalid JSON: ${error.message}`);
  process.exit(1);
}

if (register.schema_version !== 1) {
  failures.push(`${registerPath}: schema_version must be 1`);
}
requireNonEmpty(register.policy?.directive, `${registerPath}: policy.directive`);
requireNonEmpty(
  register.policy?.runtime_style_directive,
  `${registerPath}: policy.runtime_style_directive`,
);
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
    failures.push(`${registerPath}: Next style exception review expired on ${register.policy.review_by}`);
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

  if (
    !Number.isInteger(entry.expected_style_attribute_occurrences) ||
    entry.expected_style_attribute_occurrences < 0
  ) {
    failures.push(`${label}.expected_style_attribute_occurrences must be a non-negative integer`);
  }
  if (
    !Number.isInteger(entry.expected_runtime_style_element_occurrences) ||
    entry.expected_runtime_style_element_occurrences < 0
  ) {
    failures.push(
      `${label}.expected_runtime_style_element_occurrences must be a non-negative integer`,
    );
  }
  if (
    entry.expected_style_attribute_occurrences === 0 &&
    entry.expected_runtime_style_element_occurrences === 0
  ) {
    failures.push(`${label}: entry must register at least one observed CSP style site`);
  }

  if (typeof entry.path === "string") {
    const allowedPath = sourceRoots.some((root) => entry.path.startsWith(`${root}/`));
    if (!allowedPath || !/\.(?:jsx|tsx)$/.test(entry.path)) {
      failures.push(`${label}.path must be a JSX/TSX file under a reviewed Next source root`);
    }
  }
  if (registered.has(entry.path)) {
    failures.push(`${registerPath}: duplicate exception path ${entry.path}`);
  } else {
    registered.set(entry.path, entry);
  }

  if (typeof entry.path !== "string" || !exists(entry.path)) {
    failures.push(`${entry.path}: registered Next style source file does not exist`);
    continue;
  }
  const source = read(entry.path);
  const actualStyleAttributes = styleAttributeCount(source);
  const actualStyleElements = runtimeStyleElementCount(source);
  if (actualStyleAttributes !== entry.expected_style_attribute_occurrences) {
    failures.push(
      `${entry.path}: expected exactly ${entry.expected_style_attribute_occurrences} JSX style prop(s), found ${actualStyleAttributes}`,
    );
  }
  if (actualStyleElements !== entry.expected_runtime_style_element_occurrences) {
    failures.push(
      `${entry.path}: expected exactly ${entry.expected_runtime_style_element_occurrences} runtime style element(s), found ${actualStyleElements}`,
    );
  }
}

const nextFiles = [...new Set(sourceRoots.flatMap(collectNextSourceFiles))].sort();
const observed = new Map();
let totalStyleAttributes = 0;
let totalStyleElements = 0;
let totalDomStyleWrites = 0;
for (const relativePath of nextFiles) {
  const source = read(relativePath);
  const styleAttributes = styleAttributeCount(source);
  const styleElements = runtimeStyleElementCount(source);
  const domStyleWrites = domStyleWriteCount(source);
  totalStyleAttributes += styleAttributes;
  totalStyleElements += styleElements;
  totalDomStyleWrites += domStyleWrites;
  if (styleAttributes > 0 || styleElements > 0) {
    observed.set(relativePath, { styleAttributes, styleElements });
  }
  if (domStyleWrites > 0) {
    failures.push(
      `${relativePath}: found ${domStyleWrites} direct DOM style write(s); use a reviewed class, attribute, or adapter`,
    );
  }
}

for (const [relativePath, counts] of observed) {
  if (!registered.has(relativePath)) {
    failures.push(
      `${relativePath}: found ${counts.styleAttributes} JSX style prop(s) and ${counts.styleElements} runtime style element(s) without a register entry`,
    );
  }
}
for (const relativePath of registered.keys()) {
  if (!observed.has(relativePath)) {
    failures.push(`${relativePath}: stale Next style exception entry has no observed CSP style site`);
  }
}

if (totalStyleAttributes > maxStyleAttributeSites) {
  failures.push(
    `${registerPath}: observed ${totalStyleAttributes} JSX style props exceeds ratchet ${maxStyleAttributeSites}`,
  );
}
if (totalStyleElements > maxRuntimeStyleElements) {
  failures.push(
    `${registerPath}: observed ${totalStyleElements} runtime style elements exceeds ratchet ${maxRuntimeStyleElements}`,
  );
}
if (totalDomStyleWrites !== 0) {
  failures.push(`${registerPath}: direct DOM style write ratchet is zero, found ${totalDomStyleWrites}`);
}

requireMarkers("apps/admin/index.html", [
  '<meta name="color-scheme" content="light dark" />',
  'document.documentElement.classList.toggle("dark", theme === "dark")',
  'document.documentElement.classList.remove("dark")',
]);
forbidMarkers("apps/admin/index.html", ["document.documentElement.style", " style="]);
requireMarkers("apps/admin/input.css", [
  ":root {",
  "color-scheme: light;",
  ".dark {",
  "color-scheme: dark;",
]);
requireMarkers("apps/server/src/middleware/security_headers.rs", [
  "style-src-attr 'unsafe-inline'",
  "style-src-attr 'none'",
  "content-security-policy-report-only",
]);
requireMarkers("apps/next-admin/src/shared/lib/themes/theme-provider.tsx", [
  "enableColorScheme={false}",
  "disableTransitionOnChange={false}",
  "bindDocumentTheme(document)",
]);
requireMarkers("apps/next-admin/src/shared/lib/themes/document-theme.ts", [
  "root.classList.contains('dark')",
  "root.classList.add('theme-switching')",
  "root.classList.remove('theme-switching')",
]);
forbidMarkers("apps/next-admin/src/shared/lib/themes/document-theme.ts", [
  ".style.", "createElement('style')", 'createElement("style")',
]);
requireMarkers("apps/next-admin/src/styles/globals.css", [
  "color-scheme: light;", "color-scheme: dark;", ":root.theme-switching",
  ".admin-route-loading", "prefers-reduced-motion",
]);
requireMarkers("apps/next-admin/src/app/loading.tsx", [
  "<progress", "admin-route-loading", "aria-label={t('routeLoading')}",
]);
forbidMarkers("apps/next-admin/src/app/layout.tsx", [
  "NextTopLoader", "dangerouslySetInnerHTML", "disableTransitionOnChange", "enableColorScheme",
]);
forbidMarkers("apps/next-admin/package.json", ['"nextjs-toploader"']);
forbidMarkers("apps/next-admin/package-lock.json", ['"nextjs-toploader"', '"node_modules/nprogress"']);
requireMarkers("apps/next-admin/src/shared/ui/forms/form-textarea.tsx", [
  "const TEXTAREA_RESIZE_CLASSES",
  "NonNullable<TextareaConfig['resize']>",
  "className={TEXTAREA_RESIZE_CLASSES[resize]}",
]);
forbidMarkers("apps/next-admin/src/shared/ui/forms/form-textarea.tsx", [
  "style={{ resize }}",
]);
requireMarkers("apps/next-admin/src/shared/ui/toast/toaster.tsx", [
  "useSyncExternalStore",
  "toastStore.getSnapshot",
  "data-admin-toast={entry.kind}",
  "bg-popover text-popover-foreground",
  "toastStore.dismiss(entry.id)",
]);
forbidMarkers("apps/next-admin/src/shared/ui/toast/toaster.tsx", ["style="]);
forbidMarkers("apps/next-admin/package.json", ['"sonner"']);
forbidMarkers("apps/next-admin/packages/email/package.json", ['"sonner"']);
forbidMarkers("apps/next-admin/packages/forum/package.json", ['"sonner"']);
forbidMarkers("apps/next-admin/package-lock.json", ['"sonner"', '"node_modules/sonner"']);
if (exists("apps/next-admin/src/shared/ui/shadcn/sonner.tsx")) {
  failures.push("Legacy Next Admin notification adapter still exists");
}
for (const file of nextFiles.filter(file => file.startsWith("apps/next-admin/"))) {
  forbidMarkers(file, ["from 'sonner'", 'from "sonner"', "@/shared/ui/shadcn/sonner"]);
}
requireMarkers("apps/next-admin/src/shared/ui/shadcn/collapsible.tsx", [
  "aria-controls={contentId}",
  "aria-expanded={open}",
  "hidden={!open}",
]);
requireMarkers("apps/next-admin/src/shared/ui/shadcn/scroll-area.tsx", [
  "tabIndex={tabIndex}",
  "overflow-auto",
]);
forbidMarkers("apps/next-admin/package.json", [
  '"@radix-ui/react-collapsible"',
  '"@radix-ui/react-scroll-area"',
]);
forbidMarkers("apps/next-admin/package-lock.json", ['"node_modules/@radix-ui/react-scroll-area"']);
for (const file of nextFiles.filter(file => file.startsWith("apps/next-admin/"))) {
  forbidMarkers(file, ["from '@radix-ui/react-scroll-area'", 'from "@radix-ui/react-scroll-area"', "from '@radix-ui/react-collapsible'", 'from "@radix-ui/react-collapsible"']);
}
requireMarkers("apps/next-admin/src/shared/lib/zod.ts", ["z.config({ jitless: true })"]);
for (const file of nextFiles.filter(file => file.startsWith("apps/next-admin/") && file !== "apps/next-admin/src/shared/lib/zod.ts")) {
  forbidMarkers(file, ["from 'zod'", 'from "zod"', "from 'zod/v4", 'from "zod/v4']);
}
requireMarkers("apps/next-admin/src/widgets/app-shell/account-menu.tsx", [
  "aria-expanded",
  "aria-controls",
  "role='menu'",
  "role='menuitem'",
  "hidden={!open}",
  "useConfirmedSignOut",
]);
for (const file of [
  "apps/next-admin/src/widgets/app-shell/account-menu.tsx",
  "apps/next-admin/src/widgets/app-shell/header.tsx",
  "apps/next-admin/src/widgets/app-shell/app-sidebar.tsx",
]) {
  forbidMarkers(file, ["@/shared/ui/shadcn/dropdown-menu", "DropdownMenuContent"]);
}
if (exists("apps/next-admin/src/widgets/app-shell/header-user-menu.tsx")) {
  failures.push("Legacy independent header account menu still exists");
}
requireMarkers("apps/next-admin/src/widgets/command-palette/index.tsx", [
  "<dialog", ".showModal()", "aria-activedescendant", "role='listbox'",
  "role='option'", "advanceShortcut", "useFilteredNavItems",
]);
forbidMarkers("apps/next-admin/package.json", ['"kbar"']);
forbidMarkers("apps/next-admin/package-lock.json", ['"node_modules/kbar"']);
for (const file of nextFiles.filter(file => file.startsWith("apps/next-admin/"))) {
  forbidMarkers(file, ["from 'kbar'", 'from "kbar"', "KBarPositioner", "KBarAnimator", "KBarResults"]);
}
requireMarkers("apps/next-admin/src/shared/ui/shadcn/alert-dialog.tsx", [
  "<dialog", "role='alertdialog'", ".showModal()", ".close()", "aria-labelledby",
  "aria-describedby", "onCancel", "alert-dialog-cancel", "backdrop:bg-black/50",
]);
forbidMarkers("apps/next-admin/src/shared/ui/shadcn/alert-dialog.tsx", [
  "@radix-ui/react-alert-dialog", "AlertDialogPrimitive", "style=", "AlertDialogAction",
]);
requireMarkers("apps/next-admin/packages/blog/src/pages/categories-page.tsx", [
  "useAdminSubmission", "!pending.current", "await deleteBlogCategory(id, gqlOpts)",
  "disabled={submitting}", "reload()",
]);
requireMarkers("apps/next-admin/src/shared/ui/shadcn/sheet.tsx", [
  "<dialog", ".showModal()", "aria-labelledby", "aria-describedby", "onCancel",
  "data-mobile='true'", "open:flex", "w-[18rem]", "max-w-full",
]);
forbidMarkers("apps/next-admin/src/shared/ui/shadcn/sheet.tsx", [
  "@radix-ui/react-dialog", "SheetPrimitive", "style=",
]);
requireMarkers("apps/next-admin/src/shared/ui/shadcn/sidebar.tsx", [
  "mobileSheetId", "state !== 'collapsed' || isMobile", "slot='sidebar'",
]);
requireMarkers("apps/next-admin/src/shared/ui/shadcn/tooltip.tsx", [
  "popover='manual'", ".showPopover()", ".hidePopover()", "data-sidebar-tooltip-anchor", "Escape",
]);
forbidMarkers("apps/next-admin/src/shared/ui/shadcn/tooltip.tsx", [
  "@radix-ui/react-tooltip", "style=", "getBoundingClientRect", "document.createElement",
]);
requireMarkers("apps/next-admin/src/styles/globals.css", [
  "anchor-scope: --sidebar-tooltip-anchor", "anchor-name: --sidebar-tooltip-anchor",
  "position-anchor: --sidebar-tooltip-anchor", "position-area: right center",
]);
requireMarkers("apps/next-admin/src/shared/ui/shadcn/infobar.tsx", [
  "mobileSheetId", "slot='infobar'",
]);
requireMarkers("apps/next-admin/src/shared/ui/shadcn/progress.tsx", [
  "const progressValue = Math.min(100, Math.max(0, numericValue))",
  "viewBox='0 0 100 2'",
  "width={progressValue}",
]);
forbidMarkers("apps/next-admin/src/shared/ui/shadcn/progress.tsx", [
  "style=",
  "translateX",
]);
requireMarkers("apps/next-admin/src/widgets/data-table/data-table-skeleton.tsx", [
  "<TableHead key={columnIndex}>",
  "<TableCell key={columnIndex}>",
]);
forbidMarkers("apps/next-admin/src/widgets/data-table/data-table-skeleton.tsx", [
  "cellWidths",
  "shrinkZero",
  "style=",
]);
requireMarkers("apps/next-admin/src/shared/ui/shadcn/infobar.tsx", [
  "type InfobarProviderProps = Omit<React.ComponentProps<'div'>, 'style'>",
  "[--infobar-width:22rem]",
  "[--infobar-width-icon:3rem]",
  "data-pathname-changing={isPathnameChanging}",
  "group-data-[pathname-changing=true]:duration-0",
  "max-w-[70vw]",
]);
forbidMarkers("apps/next-admin/src/shared/ui/shadcn/infobar.tsx", [
  "style=",
  "Math.random",
  "INFOBAR_WIDTH",
  "--infobar-transition-duration",
]);
requireMarkers("apps/next-admin/src/shared/ui/shadcn/sidebar.tsx", [
  "type SidebarProviderProps = Omit<React.ComponentProps<'div'>, 'style'>",
  "[--sidebar-width:16rem]",
  "[--sidebar-width-icon:3rem]",
  "max-w-[70%]",
]);
forbidMarkers("apps/next-admin/src/shared/ui/shadcn/sidebar.tsx", [
  "style=",
  "Math.random",
  "SIDEBAR_WIDTH",
]);
requireMarkers("apps/next-frontend/packages/search/src/index.tsx", [
  "rounded-[1.75rem] border border-zinc-300 p-7",
  "grid-cols-[repeat(auto-fit,minmax(220px,1fr))]",
  "isSelected",
  "dark:border-zinc-700",
]);
forbidMarkers("apps/next-frontend/packages/search/src/index.tsx", [
  "style=",
  "React.CSSProperties",
  "background:",
]);
const adminTable = "apps/next-admin/src/widgets/data-table/data-table.tsx";
const adminTableSource = forbidMarkers(adminTable, [
  "style=",
  "getCommonPinningStyles",
]);
for (const [pattern, description] of [
  [/<TableHead\s+key=\{header\.id\}\s+colSpan=\{header\.colSpan\}(?=\s|>)/, "keyed TableHead with its column span"],
  [/<TableCell\s+key=\{cell\.id\}(?=\s|>)/, "keyed TableCell"],
]) {
  if (!pattern.test(adminTableSource)) failures.push(`${adminTable}: missing ${description}`);
}
forbidMarkers("apps/next-admin/src/shared/lib/data-table.ts", [
  "getCommonPinningStyles",
  "React.CSSProperties",
  "getIsPinned",
]);
requireMarkers("apps/next-admin/src/shared/ui/shadcn/chart.tsx", [
  "const CHART_INDICATOR_CLASSES",
  "function chartIndicatorClass",
  "chartIndicatorClass(index)",
]);
forbidMarkers("apps/next-admin/src/shared/ui/shadcn/chart.tsx", [
  "style=",
  "<style",
  "dangerouslySetInnerHTML",
  "--color-${configKey}",
  "ChartStyle",
]);
// Request-local strict CSP boundary for the Next storefront. The proxy issues
// one nonce per request; host-owned inline elements opt into it explicitly.
requireMarkers("packages/rustok-next-security/src/csp.ts", [
  "CSP_NONCE_HEADER = \"x-nonce\"",
  "CSP_POLICY_HEADER = \"Content-Security-Policy\"",
  "export function createCspNonce()",
  "export function shouldBypassCspForNonDocumentResource(",
  "export function buildStrictCsp(",
  "style-src-attr 'none'",
]);
requireMarkers("apps/next-admin/src/shared/security/admin-csp.ts", [
  "stripCspRequestHeaders(headers)",
  "createCspNonce()",
  "headers.set(CSP_POLICY_HEADER, value)",
  "CSP_REPORT_ONLY_HEADER",
  "host: 'admin'",
]);
requireMarkers("apps/next-admin/src/proxy.ts", [
  "adminDocumentCsp(",
  "RUSTOK_STRICT_CSP",
  "response.headers.set(policy.name, policy.value)",
  "private, no-store",
  "withoutAuthJsSessionCookieWrites",
]);
requireMarkers("apps/next-admin/src/app/layout.tsx", [
  "isValidCspNonce(headerNonce)",
  "nonce={nonce}",
]);
requireMarkers("apps/next-admin/src/shared/lib/themes/theme-provider.tsx", [
  "useState(nonce)",
  "nonce={documentNonce}",
]);
if (exists("apps/next-frontend/src/shared/security/csp.ts")) {
  failures.push("CSP policy still has a storefront-local duplicate");
}
requireMarkers("apps/next-frontend/src/shared/security/nonce.ts", [
  "headers()",
  "isValidCspNonce",
]);
requireMarkers("apps/next-frontend/src/proxy.ts", [
  "createCspNonce()",
  "shouldBypassCspForNonDocumentResource(",
  "CSP_NONCE_HEADER",
  "CSP_POLICY_HEADER",
  "RUSTOK_STRICT_CSP",
  "Cache-Control",
  "private, no-store",
  "matcher",
]);
requireMarkers("apps/next-frontend/src/app/layout.tsx", [
  "const nonce = await getRequestCspNonce();",
  "<DocumentNonceProvider nonce={nonce}>",
]);
requireMarkers("apps/next-frontend/src/shared/security/document-nonce.tsx", [
  "useState(() => ({ nonce }))",
  "DocumentNonceContext.Provider value={documentNonce}",
  "documentNonce === null ? requestNonce : documentNonce.nonce",
  "useDocumentCspNonce(requestNonce)",
  "type=\"application/ld+json\"",
  "nonce={nonce}",
]);
requireMarkers("apps/next-frontend/packages/rustok-pages/src/components/page-builder-content.tsx", [
  "PublishedLandingFrame stylesheet={stylesheet}",
]);
requireMarkers("apps/next-frontend/src/styles/globals.css", [
  '@import "../../packages/rustok-pages/src/components/landing-host.css";',
]);
requireMarkers("apps/next-frontend/packages/rustok-pages/src/components/landing-host.css", [
  "@layer rustok-landing-host",
  "contain: style layout !important",
  "isolation: isolate !important",
  "[data-fly-host-product-disabled]",
  "[data-fly-host-cart-disabled]",
  "[data-rustok-forum-heading-fallback=",
]);
requireMarkers("apps/next-frontend/packages/rustok-pages/src/components/published-landing-frame.tsx", [
  "landingStylesheetHref(path, stylesheet)",
  "landingStylesheetScope(path, stylesheet)",
  'rel="stylesheet"',
  'data-fly-landing-scope={scope}',
]);
requireMarkers("apps/next-frontend/src/app/published-landing.css/route.ts", [
  "parseLandingStylesheetRequest",
  "readPublishedLandingStylesheet(descriptor)",
  "scopeLandingCss(css,",
  '"Cache-Control": "private, no-store"',
  '"X-Content-Type-Options": "nosniff"',
]);
requireMarkers("apps/next-frontend/src/proxy.ts", [
  "requestHeaders.delete(LANDING_STYLESHEET_PATH_HEADER)",
  "requestHeaders.set(LANDING_STYLESHEET_PATH_HEADER, landingDocumentPath(path))",
  "NextResponse.rewrite(target, { request: { headers: requestHeaders } })",
]);
forbidMarkers("apps/next-frontend/packages/rustok-pages/src/components/page-builder-content.tsx", [
  "style={{",
  "PublishedLandingStyles",
]);
requireMarkers("apps/next-frontend/src/app/[locale]/pages/[slug]/page.tsx", [
  'stylesheet={landingStylesheetDescriptor({ kind: "page", slug }, locale, landing)}',
]);
requireMarkers("apps/next-frontend/src/app/[locale]/page.tsx", [
  "getRequestCspNonce",
  "nonce={nonce}",
]);
requireMarkers("apps/next-frontend/src/app/[locale]/blog/[slug]/page.tsx", [
  "getRequestCspNonce",
  "nonce={await getRequestCspNonce()}",
]);
requireMarkers("apps/next-frontend/packages/rustok-blog/src/components/blog-detail.tsx", [
  "nonce?: string",
  "DocumentJsonLd requestNonce={nonce} json={serializeJsonLd(jsonLd)}",
]);
requireMarkers("apps/next-frontend/src/app/not-found.tsx", [
  "getRequestCspNonce",
  "await getRequestCspNonce()",
]);
forbidMarkers("apps/next-frontend/src/app/not-found.tsx", ["style=", "<style"]);
requireMarkers("apps/next-frontend/src/app/global-error.tsx", [
  "import \"@/styles/globals.css\"",
  "onClick={() => retry()}",
  "We could not complete your request.",
]);
forbidMarkers("apps/next-frontend/src/app/global-error.tsx", [
  "style=",
  "<style",
  "error.message",
]);

for (const [relativePath, counts] of observed) {
  if (counts.styleElements > 0 && !read(relativePath).includes("nonce={nonce}")) {
    failures.push(
      `${relativePath}: runtime style element must carry the active document nonce`,
    );
  }
}

if (failures.length > 0) {
  console.error("Next CSP style boundary verification failed:");
  failures.forEach((failure) => console.error(`✗ ${failure}`));
  process.exit(Math.min(failures.length, 255));
}

console.log(
  `✔ ${totalStyleAttributes} JSX style prop(s) across ${observed.size} registered Next file(s); ${totalStyleElements} runtime style element(s); direct DOM style writes ${totalDomStyleWrites}; ratchet ${maxStyleAttributeSites}/${maxRegisteredFiles}/${maxRuntimeStyleElements}; review due ${register.policy.review_by}`,
);

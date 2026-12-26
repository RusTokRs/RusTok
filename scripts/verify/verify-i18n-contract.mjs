import fs from "node:fs";
import path from "node:path";

import { collectDbMultilingualContractFailures } from "./verify-db-multilingual-contract.mjs";

const workspaceRoot = process.cwd();
const failures = [];

function readWorkspaceFile(relativePath) {
  return fs.readFileSync(path.join(workspaceRoot, relativePath), "utf8");
}

function expectContains(relativePath, expectedSnippet, description) {
  const content = readWorkspaceFile(relativePath);
  if (!content.includes(expectedSnippet)) {
    failures.push(`${relativePath}: expected ${description}`);
  }
}

function expectNotContains(relativePath, unexpectedSnippet, description) {
  const content = readWorkspaceFile(relativePath);
  if (content.includes(unexpectedSnippet)) {
    failures.push(`${relativePath}: found ${description}`);
  }
}

function walkDirectory(relativeRoot, visitor) {
  const absoluteRoot = path.join(workspaceRoot, relativeRoot);
  if (!fs.existsSync(absoluteRoot)) {
    return;
  }

  const stack = [absoluteRoot];
  while (stack.length > 0) {
    const current = stack.pop();
    const entries = fs.readdirSync(current, { withFileTypes: true });

    for (const entry of entries) {
      const absolutePath = path.join(current, entry.name);
      const relativePath = path.relative(workspaceRoot, absolutePath);

      if (entry.isDirectory()) {
        if (
          entry.name === "node_modules" ||
          entry.name === "target" ||
          entry.name.startsWith(".") ||
          relativePath ===
            path.join("apps", "next-admin", "src", "features", "products")
        ) {
          continue;
        }
        stack.push(absolutePath);
        continue;
      }

      visitor({ absolutePath, relativePath });
    }
  }
}

// The declaration lives in the shared config module; `i18n.ts` re-exports it.
// Checking only `i18n.ts` made this gate fail the moment the constant was
// extracted, while checking only the re-export would let the value drift.
expectContains(
  "apps/next-frontend/src/i18n-config.ts",
  'export const defaultLocale = "en";',
  "apps/next-frontend to use platform fallback locale 'en'",
);
expectContains(
  "apps/next-frontend/src/i18n.ts",
  "defaultLocale",
  "apps/next-frontend request config to re-export the shared default locale",
);
expectContains(
  "apps/next-admin/src/i18n/config.ts",
  "export const defaultLocale: Locale = 'en';",
  "apps/next-admin to use platform fallback locale 'en'",
);
expectContains(
  "apps/admin/src/i18n.rs",
  'declare_module_i18n!(default = "en",',
  "admin runtime catalog to use platform fallback locale 'en'",
);
expectNotContains(
  "apps/admin/src/i18n.rs",
  'declare_module_i18n!(default = "ru",',
  "legacy Russian default in the admin runtime catalog",
);
expectContains(
  "apps/admin/src/main.rs",
  "preferred_catalog_locale_from_accept_language",
  "admin host to use the shared Accept-Language parser",
);
expectNotContains(
  "apps/admin/src/main.rs",
  "language.split(',').next()",
  "manual first-range Accept-Language selection in the admin host",
);
expectContains(
  "apps/next-admin/src/i18n/accept-language.ts",
  "} from '@rustok/next-fluent/utils';",
  "next-admin to import the shared bounded Accept-Language contract",
);
expectContains("apps/next-admin/src/i18n/accept-language.ts", "parseAcceptLanguage,", "the shared parser re-export");
expectNotContains(
  "apps/next-admin/src/i18n/request.ts",
  "item.split(';')[0]",
  "q-value-ignoring Accept-Language splitting in the next-admin host",
);
expectContains(
  "apps/next-admin/src/proxy.ts",
  "resolveEffectiveLocale({",
  "admin proxy to use the shared host locale selector",
);
expectContains(
  "apps/next-admin/src/i18n/request.ts",
  "resolveEffectiveLocale({",
  "admin request config to use the shared host locale selector",
);
expectNotContains(
  "apps/next-admin/src/proxy.ts",
  "split(',')",
  "first-range HTTP locale selection in the admin proxy",
);
expectNotContains(
  "apps/next-frontend/src/i18n.ts",
  'return "";',
  "silent empty-catalog fallback in the next-frontend request config",
);
expectNotContains(
  "apps/next-admin/src/i18n/request.ts",
  "return '';",
  "silent empty-catalog fallback in the next-admin request config",
);
expectContains(
  "crates/modules/rustok-modules/src/static_package.rs",
  "rustok_api::normalize_locale_tag(locale)",
  "module UI i18n validation to normalize locale tags via rustok-api",
);
expectNotContains(
  "crates/modules/rustok-modules/src/static_package.rs",
  "is_valid_locale_key(",
  "legacy short-form locale validator in manifest i18n contract",
);
expectNotContains(
  "crates/libs/rustok-core/src/field_schema.rs",
  "LOCALE_KEY_REGEX",
  "legacy locale regex in rustok-core field schema",
);
expectNotContains(
  "crates/modules/rustok-ai/src/metrics.rs",
  "fn locale_tags_match(",
  "duplicate locale matcher in rustok-ai metrics",
);
expectNotContains(
  "crates/modules/rustok-ai/src/metrics.rs",
  "fn normalize_locale_tag(",
  "duplicate locale normalizer in rustok-ai metrics",
);
expectContains(
  "crates/ui/rustok-ui-i18n/src/lazy.rs",
  "pub struct LazyUiMessages",
  "the shared per-locale lazy catalog facade",
);
expectContains(
  "crates/ui/rustok-ui-i18n/src/macros.rs",
  "LazyUiMessages",
  "module macro support for opt-in per-locale lazy catalogs",
);
expectContains(
  "crates/ui/rustok-ui-i18n/src/accept_language.rs",
  "pub fn try_parse_accept_language",
  "the shared bounded Accept-Language parser",
);
expectContains(
  "crates/libs/rustok-api/src/locale.rs",
  "rustok_ui_i18n::parse_accept_language(header)",
  "rustok-api ranked runtime preferences to delegate Accept-Language parsing to rustok-ui-i18n",
);

expectContains(
  "crates/libs/rustok-api/src/locale.rs",
  "rustok_ui_i18n::normalize_locale_tag",
  "rustok-api locale canonicalization to delegate Unicode/CLDR normalization to rustok-ui-i18n",
);
expectNotContains(
  "crates/libs/rustok-api/src/locale.rs",
  'let candidate = raw.trim().replace(\'_\', "-")',
  "legacy hand-written locale normalization in rustok-api",
);
expectNotContains(
  "crates/modules/rustok-page-builder/src/locale.rs",
  "fn parse_accept_language(",
  "a duplicate Page Builder Accept-Language parser",
);
expectContains(
  "crates/modules/rustok-page-builder/ports/src/locale.rs",
  "rustok_ui_i18n::normalize_locale_tag",
  "portable Page Builder locale context to use the canonical platform normalizer",
);
expectNotContains(
  "crates/modules/rustok-page-builder/ports/src/locale.rs",
  "fn parse_accept_language(",
  "a duplicate portable Page Builder Accept-Language parser",
);
// Fly inverts the platform i18n dependency behind the `LocaleResolver` trait
// (`platform-i18n` feature, on by default) so the crate stays extractable.
// Host builds must still delegate locale identity to rustok-ui-i18n through
// the platform resolver, and runtime materialization must route every
// normalization/fallback decision through that resolver.
expectContains(
  "crates/ui/fly/src/locale_resolver.rs",
  "rustok_ui_i18n::normalize_locale_tag(locale)",
  "fly platform locale resolver to delegate canonicalization to rustok-ui-i18n",
);
expectContains(
  "crates/ui/fly/src/locale_resolver.rs",
  "rustok_ui_i18n::locale_fallback_chain(locale)",
  "fly platform locale resolver to share the platform fallback chain",
);
expectContains(
  "crates/ui/fly/src/runtime_locale.rs",
  "default_locale_resolver().normalize_tag(locale)",
  "fly runtime locale canonicalization to go through the configured LocaleResolver",
);
expectContains(
  "crates/ui/fly/src/runtime_locale.rs",
  "default_locale_resolver().fallback_chain(locale)",
  "fly localized-value selection to go through the configured LocaleResolver",
);
expectNotContains(
  "crates/ui/fly/src/runtime_locale.rs",
  "to_ascii_lowercase()",
  "the lowercasing locale normalizer that produced non-canonical tags like 'ru-ru'",
);
expectContains(
  "crates/libs/rustok-api/src/locale.rs",
  "rustok_ui_i18n::locale_fallback_chain(normalized.as_str())",
  "rustok-api fallback candidates to share the platform fallback chain",
);

const forbiddenLocaleDefaultPatterns = [
  "default('en')",
  "locale: 'en'",
  "|| 'en'",
  "?? 'en'",
];

walkDirectory(
  path.join("apps", "next-admin", "src", "features"),
  ({ absolutePath, relativePath }) => {
    if (!absolutePath.endsWith(".ts") && !absolutePath.endsWith(".tsx")) {
      return;
    }

    const content = fs.readFileSync(absolutePath, "utf8");
    for (const pattern of forbiddenLocaleDefaultPatterns) {
      if (content.includes(pattern)) {
        failures.push(
          `${relativePath}: found forbidden locale default pattern ${JSON.stringify(pattern)}`,
        );
      }
    }
  },
);

// The portable Tenant ports package owns the contract; the native runtime
// must reexport it rather than redeclare a potentially writable variant.
const portableLocalePorts = readWorkspaceFile("crates/modules/rustok-tenant/ports/src/lib.rs");
const nativeLocalePorts = readWorkspaceFile("crates/modules/rustok-tenant/src/ports.rs");
const sharedLocalePort = portableLocalePorts.match(
  /pub trait TenantLocalePolicyPort[^\{]*\{([^}]*)\}/s,
)?.[1] ?? "";
const localeMethods = [...sharedLocalePort.matchAll(/\bfn\s+(\w+)\b/g)].map((match) => match[1]);
if (
  localeMethods.length !== 1 ||
  localeMethods[0] !== "read_locale_policy" ||
  !/async\s+fn\s+read_locale_policy\s*\(\s*&self,\s*context:\s*PortContext,?\s*\)\s*->\s*Result<TenantLocalePolicyProjection,\s*PortError>\s*;/.test(sharedLocalePort) ||
  !/pub\s+use\s+rustok_tenant_ports::\*\s*;/.test(nativeLocalePorts) ||
  /pub\s+trait\s+TenantLocalePolicyPort\b/.test(nativeLocalePorts)
) {
  failures.push("TenantLocalePolicyPort must expose only the read-only locale policy to modules");
}

const siteLanguageWriter = path.join(
  "crates", "modules", "rustok-tenant", "admin", "src", "transport", "locale_policy.rs",
);
for (const root of ["apps", "crates"]) {
  walkDirectory(root, ({ absolutePath, relativePath }) => {
    const parts = relativePath.split(path.sep);
    if (!absolutePath.endsWith(".rs") || !parts.includes("src") ||
        parts.includes("tests") || relativePath.endsWith("_tests.rs") ||
        relativePath === siteLanguageWriter) {
      return;
    }
    const source = fs.readFileSync(absolutePath, "utf8");
    if (/[.:]\s*replace_locale_policy\s*\(/.test(source)) {
      failures.push(`${relativePath}: only Tenant admin may replace site languages`);
    }
  });
}

expectNotContains(
  "apps/next-admin/packages/rustok-product/src/components/products/product-general-card.tsx",
  "onAddLocale",
  "a product-local language creation control",
);
expectContains(
  "apps/next-admin/packages/rustok-product/src/pages/product-editor-workspace.tsx",
  "fetchSiteLanguageSelection(session)",
  "the shared site language projection",
);

failures.push(...collectDbMultilingualContractFailures(workspaceRoot));

if (failures.length > 0) {
  console.error("i18n contract drift detected:");
  for (const failure of failures) {
    console.error(`- ${failure}`);
  }
  process.exit(1);
}

console.log("OK  i18n contract");

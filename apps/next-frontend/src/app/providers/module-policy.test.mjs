import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import swc from "next/dist/build/swc/index.js";
import React from "react";

let swcLoaded = false;

async function load(path, mocks) {
  const source = await readFile(new URL(path, import.meta.url), "utf8");
  if (!swcLoaded) {
    await swc.loadBindings();
    swcLoaded = true;
  }
  const filename = path.split("?")[0];
  const js = (
    await swc.transform(source, {
      filename,
      jsc: {
        parser: {
          syntax: "typescript",
          tsx: filename.endsWith(".tsx"),
        },
        transform: {
          react: {
            runtime: "automatic",
          },
        },
      },
      module: {
        type: "commonjs",
      },
    })
  ).code;
  const mockModule = { exports: {} };
  const require = (id) => {
    if (id === "react/jsx-runtime")
      return {
        jsx: React.createElement,
        jsxs: React.createElement,
        Fragment: React.Fragment,
      };
    if (id in mocks) return mocks[id];
    throw new Error(`Unexpected import ${id}`);
  };
  new Function("module", "exports", "require", "process", js)(
    mockModule,
    mockModule.exports,
    require,
    { env: {} },
  );
  return { api: mockModule.exports, source };
}

test("storefront availability rejects missing scope, partial errors, invalid responses and capped lists", async () => {
  let result;
  const calls = [];
  const { api, source } = await load("../../shared/api/modules.ts", {
    "@/shared/lib/graphql.server": {
      storefrontGraphql: async (args) => {
        calls.push(args);
        return result;
      },
    },
  });
  const server = await readFile(
    new URL("../../../../server/src/graphql/queries.rs", import.meta.url),
    "utf8",
  );
  assert.match(server, /limit\.unwrap_or\(100\)\.clamp\(1, 100\)/);
  assert.match(source, /storefrontEnabledModules\(limit: 100\)/);
  await assert.rejects(api.fetchEnabledModules(null), /scope/);
  await assert.rejects(api.fetchEnabledModules("  "), /scope/);
  assert.equal(calls.length, 0);
  for (const response of [
    { errors: [{ message: "denied" }], data: { storefrontEnabledModules: ["forum"] } },
    {},
    { data: { storefrontEnabledModules: null } },
    { data: { storefrontEnabledModules: ["ok", 3] } },
    { data: { storefrontEnabledModules: [""] } },
  ]) {
    result = response;
    await assert.rejects(api.fetchEnabledModules("demo"));
  }
  const modules = Array.from({ length: 101 }, (_, i) => `module_${i}`);
  result = { data: { storefrontEnabledModules: modules.slice(0, 99) } };
  assert.equal((await api.fetchEnabledModules("demo")).length, 99);
  for (const count of [100, 101]) {
    result = { data: { storefrontEnabledModules: modules.slice(0, count) } };
    await assert.rejects(api.fetchEnabledModules("demo"), /incomplete/);
  }
  result = { data: { storefrontEnabledModules: ["forum", "blog", "forum"] } };
  assert.deepEqual(await api.fetchEnabledModules("demo"), ["blog", "forum"]);
  result = { data: { storefrontEnabledModules: [] } };
  assert.deepEqual(await api.fetchEnabledModules("demo"), []);
  assert.equal(calls.at(-1).tenant, "demo");
});

test("provider and guard show policy errors instead of an empty policy or not-found", async () => {
  let modules = ["forum"];
  const fetchEnabledModules = async () => {
    if (modules instanceof Error) throw modules;
    return modules;
  };
  const errorView = () => null;
  const clientProvider = () => null;
  let notFoundCount = 0;
  const mocks = {
    "@/shared/api/modules": {
      fetchEnabledModules,
      getStorefrontTenantSlug: () => "demo",
      getStorefrontTenantId: () => null,
    },
    "@/shared/lib/enabled-modules-context": {
      EnabledModulesClientProvider: clientProvider,
    },
    "./module-policy-error": { ModulePolicyError: errorView },
    "next/navigation": {
      notFound: () => {
        notFoundCount++;
        throw new Error("not found");
      },
    },
  };
  const { api: provider } = await load("./enabled-modules-provider.tsx", mocks);
  const { api: guard } = await load("./module-guard.tsx", mocks);
  const children = React.createElement("span", null, "content");
  const props = { slug: "forum", children };
  assert.equal(
    (await provider.EnabledModulesProvider({ children })).type,
    clientProvider,
  );
  assert.equal((await guard.ModuleGuard(props)).props.children, children);
  modules = new Error("backend down");
  assert.equal(
    (await provider.EnabledModulesProvider({ children })).type,
    errorView,
  );
  assert.equal(
    (await guard.ModuleGuard({ ...props, fallback: "disabled" })).type,
    errorView,
  );
  assert.equal(notFoundCount, 0);
  modules = [];
  assert.equal(
    (await guard.ModuleGuard({ ...props, fallback: "disabled" })).props
      .children,
    "disabled",
  );
  await assert.rejects(guard.ModuleGuard(props), /not found/);
  assert.equal(notFoundCount, 1);
});

test("localized availability error retries the current route", async () => {
  let refreshed = 0;
  const { api } = await load("./module-policy-error.tsx", {
    "@rustok/next-fluent/client": { useTranslations: () => (key) => key },
    "next/navigation": {
      useRouter: () => ({
        refresh: () => {
          refreshed++;
        },
      }),
    },
  });
  const view = api.ModulePolicyError();
  const children = view.props.children.props.children;
  assert.equal(children[0].props.children, "title");
  assert.equal(children[1].props.children, "description");
  assert.equal(children[2].props.children, "retry");
  children[2].props.onClick();
  assert.equal(refreshed, 1);
});

test("home composition shows a retryable policy error when its own read fails", async () => {
  const errorView = () => null;
  const translations = Object.assign(() => "", { raw: () => [] });
  const { api } = await load("../[locale]/page.tsx", {
    react: { cache: (fn) => fn, Suspense: React.Suspense },
    "@/shared/locale/shopper-navigation": { default: () => null },
    "@/features/section-home/navigation": { StorefrontSectionNavigation: () => null },
    "@/features/section-home/routes": { getSectionIndexHref: () => "/en/blog" },
    "@rustok/pages-frontend": { fetchPublishedHomePage: () => assert.fail("home read without policy") },
    "lucide-react": {},
    "@rustok/next-fluent/server": { getTranslations: async () => translations },
    "@/modules": {
      getModulesForSlot: () => {
        assert.fail("no composition without policy");
      },
    },
    "@/shared/api/modules": {
      getStorefrontTenantSlug: () => "demo",
      getStorefrontTenantId: () => null,
      fetchEnabledModules: async () => {
        throw new Error("unavailable");
      },
    },
    "@/shared/seo/metadata": {},
    "@/shared/seo/runtime": {},
    "@/shared/seo/request-site.server": {},
    "@/shared/security/nonce": {},
    "@/shared/security/document-nonce": { DocumentJsonLd: () => null },
    "@/shared/lib/graphql.server": {},
    "@/shared/ui/base/button": {},
    "@/app/providers/module-policy-error": { ModulePolicyError: errorView },
  });
  const view = await api.default({
    params: Promise.resolve({ locale: "en" }),
    searchParams: Promise.resolve({}),
  });
  assert.equal(view.type, errorView);
});

test("home routes use the assigned publication only when Pages is effective", async () => {
  const translations = Object.assign(() => "", { raw: () => [] });
  const pageContent = () => null;
  const rootSeo = {
    route: { canonicalUrl: "/en" },
    document: { title: "Generic", description: "Generic", robots: { index: true, follow: true } },
  };
  const assigned = {
    title: "Spring collection",
    description: "An assigned home",
    landing: { locale: "fr", html: "<h1>Spring</h1>", css: "", artifactHash: "a".repeat(64) },
  };
  for (const effective of [true, false]) {
    let ownerReads = 0;
    const { api } = await load("../[locale]/page.tsx", {
      react: { cache: (fn) => fn, Suspense: React.Suspense },
      "@/shared/locale/shopper-navigation": { default: () => null },
      "@/features/section-home/navigation": { StorefrontSectionNavigation: () => null },
      "@/features/section-home/routes": { getSectionIndexHref: () => "/en/blog" },
      "@rustok/pages-frontend": {
        fetchPublishedHomePage: async (locale, tenant) => {
          assert.deepEqual([locale, tenant], ["en", "demo"]);
          ownerReads++;
          return assigned;
        },
        landingStylesheetDescriptor: (source, locale, landing) => {
          assert.deepEqual([source, locale, landing], [{ kind: "home" }, "en", assigned.landing]);
          return null;
        },
        PageBuilderContent: pageContent,
      },
      "lucide-react": {},
      "@rustok/next-fluent/server": { getTranslations: async () => translations },
      "@/modules": { getModulesForSlot: () => [] },
      "@/shared/api/modules": {
        getStorefrontTenantSlug: () => "demo",
        getStorefrontTenantId: () => null,
        fetchEnabledModules: async () => effective ? ["pages"] : [],
      },
      "@/shared/seo/metadata": {
        buildSeoStructuredDataScripts: () => [],
      },
      "@/shared/seo/request-site.server": { buildRequestSeoMetadata: async (options) => options },
      "@/shared/seo/runtime": { resolveSeoPageContextForRoute: async () => ({ context: rootSeo }) },
      "@/shared/security/nonce": { getRequestCspNonce: async () => "request-nonce" },
      "@/shared/security/document-nonce": { DocumentJsonLd: () => null },
      "@/shared/lib/graphql.server": {},
      "@/shared/ui/base/button": {},
      "@/app/providers/module-policy-error": {},
    });
    const input = { params: Promise.resolve({ locale: "en" }), searchParams: Promise.resolve({}) };
    const [view, metadata] = await Promise.all([api.default(input), api.generateMetadata(input)]);
    assert.equal(metadata.path, "/");
    assert.equal(metadata.context.route, rootSeo.route);
    assert.equal(metadata.context.document.title, effective ? assigned.title : rootSeo.document.title);
    const main = view.props.children;
    if (effective) {
      assert.equal(main.props.children.type, pageContent);
      assert.deepEqual(main.props.children.props, {
        html: assigned.landing.html,
        stylesheet: null,
        contentLocale: assigned.landing.locale,
      });
      assert.ok(ownerReads > 0);
    } else {
      assert.equal(ownerReads, 0);
      assert.notEqual(main.props.children.type, pageContent);
    }
  }
});

import { buildRequestSeoMetadata } from "@/shared/seo/request-site.server";
import type { Metadata } from "next";
import { cache, Suspense, type ReactNode } from "react";
import { fetchPublishedHomePage, landingStylesheetDescriptor, PageBuilderContent } from "@rustok/pages-frontend";
import Link from "@/shared/locale/shopper-navigation";
import { CheckCircle2, Rocket, Sparkles } from "lucide-react";
import { getTranslations } from "@rustok/next-fluent/server";

import { getModulesForSlot } from "@/modules";
import {
  fetchEnabledModules,
  getStorefrontTenantSlug,
  getStorefrontTenantId,
} from "@/shared/api/modules";
import {
  buildSeoStructuredDataScripts,
  type SeoStructuredDataScript,
} from "@/shared/seo/metadata";
import { resolveSeoPageContextForRoute } from "@/shared/seo/runtime";
import { getRequestCspNonce } from "@/shared/security/nonce";
import { DocumentJsonLd } from "@/shared/security/document-nonce";
import { storefrontGraphql } from "@/shared/lib/graphql.server";
import { Button } from "@/shared/ui/base/button";
import { ModulePolicyError } from "@/app/providers/module-policy-error";
import { StorefrontSectionNavigation } from "@/features/section-home/navigation";
import { getSectionIndexHref } from "@/features/section-home/routes";

const HOME_ROUTE = "/";
const loadHomeEnabledModules = cache(fetchEnabledModules);

async function loadAssignedHome(locale: string, tenantSlug: string | null, modules: readonly string[]) {
  if (!modules.includes("pages")) return null;
  try {
    return await fetchPublishedHomePage(locale, tenantSlug);
  } catch {
    // A missing or unavailable optional landing preserves the built-in storefront home.
    return null;
  }
}

function HomeDocument({ children, scripts, nonce }: {
  children: ReactNode;
  scripts: SeoStructuredDataScript[];
  nonce?: string;
}) {
  return (
    <>
      {children}
      {scripts.map((script) => (
        <DocumentJsonLd key={script.key} requestNonce={nonce} json={script.json} />
      ))}
    </>
  );
}

async function resolveHomeSeoContext(locale: string) {
  return resolveSeoPageContextForRoute({
    locale,
    route: HOME_ROUTE,
  });
}

export async function generateMetadata({
  params,
}: {
  params: Promise<{ locale: string }>;
}): Promise<Metadata> {
  const { locale } = await params;
  const tenantSlug = getStorefrontTenantSlug();
  const [seoResolution, assigned] = await Promise.all([
    resolveHomeSeoContext(locale),
    loadHomeEnabledModules(tenantSlug)
      .then((modules) => loadAssignedHome(locale, tenantSlug, modules))
      .catch(() => null),
  ]);
  const title = assigned?.title?.trim() || undefined;
  const description = assigned?.description?.trim() || undefined;
  const rootSeo = seoResolution.context;
  const context = rootSeo && (title || description)
    ? {
        ...rootSeo,
        document: {
          ...rootSeo.document,
          title: title ?? rootSeo.document.title,
          description: description ?? rootSeo.document.description,
        },
      }
    : rootSeo;

  return buildRequestSeoMetadata({
    locale,
    title,
    description,
    path: HOME_ROUTE,
    context,
  });
}

export default async function StorefrontHome({
  params,
  searchParams,
}: {
  params: Promise<{ locale: string }>;
  searchParams: Promise<Record<string, string | string[] | undefined>>;
}) {
  const { locale } = await params;
  const tenantSlug = getStorefrontTenantSlug();
  let enabledModules: string[];
  try {
    enabledModules = await loadHomeEnabledModules(tenantSlug);
  } catch {
    return <ModulePolicyError />;
  }
  const [assigned, seoResolution, nonce] = await Promise.all([
    loadAssignedHome(locale, tenantSlug, enabledModules),
    resolveHomeSeoContext(locale),
    getRequestCspNonce(),
  ]);
  const structuredDataScripts = buildSeoStructuredDataScripts(seoResolution.context);

  if (assigned) {
    const { landing } = assigned;
    return (
      <HomeDocument scripts={structuredDataScripts} nonce={nonce}>
        <main className="rustok-page-wrapper min-h-screen">
          <PageBuilderContent
            html={landing.html}
            stylesheet={landingStylesheetDescriptor({ kind: "home" }, locale, landing)}
            contentLocale={landing.locale}
          />
        </main>
      </HomeDocument>
    );
  }

  const resolvedSearchParams = await searchParams;
  const t = await getTranslations("Storefront");
  const features = (t as any).raw("features") as string[];
  const chips = (t as any).raw("chips") as string[];
  const afterHeroSections = getModulesForSlot("home:afterHero", enabledModules);
  const afterCatalogSections = getModulesForSlot(
    "home:afterCatalog",
    enabledModules,
  );
  const beforeFooterSections = getModulesForSlot(
    "home:beforeFooter",
    enabledModules,
  );
  const storefrontContext = {
    locale,
    searchParams: resolvedSearchParams,
    enabledModules,
    tenantSlug,
    tenantId: getStorefrontTenantId(),
    graphql: storefrontGraphql,
    sectionIndexHrefs: {
      blog: enabledModules.includes("blog") ? await getSectionIndexHref("blog", locale) : undefined,
    },
  };
  return (
    <HomeDocument scripts={structuredDataScripts} nonce={nonce}>
      <main className="min-h-screen bg-background">
        <section className="mx-auto max-w-6xl px-6 py-16">
          <div className="grid gap-10 lg:grid-cols-[1.1fr_0.9fr] lg:items-center">
            <div>
              <p className="text-sm font-semibold uppercase tracking-wide text-primary">
                {t("eyebrow")}
              </p>
              <h1 className="mt-3 text-4xl font-semibold text-foreground sm:text-5xl">
                {t("title")}
              </h1>
              <p className="mt-4 text-lg text-muted-foreground">
                {t("subtitle")}
              </p>
              <div className="mt-6 flex flex-wrap gap-3">
                {enabledModules.includes("product") && (
                  <Button size="lg" asChild>
                    <Link href={`/${locale}/products`}>{t("primaryCta")}</Link>
                  </Button>
                )}
                <Button size="lg" variant="outline" asChild>
                  <a href="#about">{t("secondaryCta")}</a>
                </Button>
              </div>
              <Suspense fallback={null}>
                <StorefrontSectionNavigation locale={locale} tenantSlug={tenantSlug} enabledModules={enabledModules} />
              </Suspense>
              <ul className="mt-8 space-y-3 text-sm text-muted-foreground">
                {features.map((feature) => (
                  <li key={feature} className="flex items-center gap-2">
                    <CheckCircle2 className="h-4 w-4 text-emerald-500" />
                    {feature}
                  </li>
                ))}
              </ul>
            </div>
            <div id="about" className="scroll-mt-24 rounded-3xl border border-border bg-secondary p-6 shadow-sm">
              <div className="space-y-6">
                <div className="rounded-2xl border border-border bg-card p-4 shadow-sm">
                  <div className="flex items-center gap-3">
                    <div className="flex h-10 w-10 items-center justify-center rounded-full bg-primary/10 text-primary">
                      <Rocket className="h-5 w-5" />
                    </div>
                    <div>
                      <p className="text-sm font-semibold text-card-foreground">
                        {t("cards.launchTitle")}
                      </p>
                      <p className="text-xs text-muted-foreground">
                        {t("cards.launchDescription")}
                      </p>
                    </div>
                  </div>
                </div>
                <div className="rounded-2xl border border-border bg-card p-4 shadow-sm">
                  <div className="flex items-center gap-3">
                    <div className="flex h-10 w-10 items-center justify-center rounded-full bg-amber-100 text-amber-600 dark:bg-amber-900/30 dark:text-amber-400">
                      <Sparkles className="h-5 w-5" />
                    </div>
                    <div>
                      <p className="text-sm font-semibold text-card-foreground">
                        {t("cards.flexTitle")}
                      </p>
                      <p className="text-xs text-muted-foreground">
                        {t("cards.flexDescription")}
                      </p>
                    </div>
                  </div>
                </div>
                <div className="rounded-2xl border border-border bg-card p-4 shadow-sm">
                  <p className="text-sm font-semibold text-card-foreground">
                    {t("cards.stackTitle")}
                  </p>
                  <div className="mt-3 flex flex-wrap gap-2 text-xs">
                    {chips.map((chip) => (
                      <span
                        key={chip}
                        className="inline-flex items-center rounded-full border border-border px-2.5 py-0.5 text-foreground"
                      >
                        {chip}
                      </span>
                    ))}
                  </div>
                </div>
                <div className="rounded-lg border border-primary/20 bg-primary/5 px-4 py-3 text-sm text-foreground">
                  <h3 className="font-semibold">{t("alertTitle")}</h3>
                  <p className="mt-1 text-muted-foreground">
                    {t("alertDescription")}
                  </p>
                </div>
              </div>
            </div>
          </div>
        </section>
        {afterHeroSections.map((module) => (
          <section key={module.id} className="mx-auto max-w-6xl px-6 pb-12">
            {module.render(storefrontContext)}
          </section>
        ))}
        {afterCatalogSections.map((module) => (
          <section key={module.id} className="mx-auto max-w-6xl px-6 pb-12">
            {module.render(storefrontContext)}
          </section>
        ))}
        {beforeFooterSections.map((module) => (
          <section key={module.id} className="mx-auto max-w-6xl px-6 pb-12">
            {module.render(storefrontContext)}
          </section>
        ))}
      </main>
    </HomeDocument>
  );
}

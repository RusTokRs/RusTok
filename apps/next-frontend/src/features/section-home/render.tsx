import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { BlogListingView } from "@rustok/blog-frontend";
import { forLocale } from "@rustok/next-fluent/server";
import { storefrontLanguageHref } from "@/shared/locale/public-path";
import { readStorefrontLocaleMode } from "@/shared/locale/read-storefront-mode";
import { buildRequestSeoMetadata } from "@/shared/seo/request-site.server";
import { resolveSeoPageContextForRoute } from "@/shared/seo/runtime";
import { blogIndexMetadata, renderBlogIndex, type BlogArchiveView } from "./blog-index";
import { renderForumIndex } from "./forum-index";
import {
  admitSectionIndex, resolveSectionIndex, sectionIndexHref,
  type SectionIndex, type SectionQuery,
} from "./routes";

export interface IndexProps {
  params: Promise<{ locale: string }>;
  searchParams: Promise<SectionQuery>;
}

export async function sectionIndexMetadata(locale: string, requested: string, legacy?: SectionIndex): Promise<Metadata> {
  const match = await resolveSectionIndex(locale, requested, legacy);
  if (!match) notFound();
  if (match.section === "blog") return blogIndexMetadata(locale, match.canonical, match.routes);
  const seo = await resolveSeoPageContextForRoute({ locale, route: "/modules/forum" });
  const isRu = locale === "ru";
  const metadata = await buildRequestSeoMetadata({
    locale,
    path: "/" + match.canonical,
    title: isRu ? "Форум | RusToK" : "Community Forum | RusToK",
    description: isRu ? "Обсуждения сообщества и база знаний" : "Community discussions and knowledge base",
    context: seo.context,
  });
  const href = sectionIndexHref(locale, match.canonical);
  return {
    ...metadata,
    alternates: {
      ...metadata.alternates,
      canonical: href,
      languages: Object.fromEntries(Array.from(match.routes, ([language, path]) => [language, sectionIndexHref(language, path)])),
    },
    ...(metadata.openGraph && { openGraph: { ...metadata.openGraph, url: href } }),
  };
}

async function LanguageLinks({ locale, routes }: { locale: string; routes: ReadonlyMap<string, string> }) {
  if (routes.size < 2) return null;
  const [mode, t] = await Promise.all([readStorefrontLocaleMode(), forLocale(locale, "SectionIndex")]);
  return (
    <nav aria-label={t("languages")} className="text-sm">
      <ul className="flex flex-wrap gap-x-4 gap-y-1">
        {Array.from(routes, ([language, path]) => {
          const localizedName = new Intl.DisplayNames([language], { type: "language" }).of(language) ?? language;
          const href = sectionIndexHref(language, path);
          return (
            <li key={language}>
              {language === locale ? (
                <span aria-current="page" lang={language} className="font-semibold">{localizedName}</span>
              ) : (
                <a className="underline" href={mode ? storefrontLanguageHref(href) : href} hrefLang={language} lang={language}>
                  {localizedName}
                </a>
              )}
            </li>
          );
        })}
      </ul>
    </nav>
  );
}

export async function renderSectionIndex(
  locale: string,
  requested: string,
  query: SectionQuery,
  { legacySection, blogArchiveView = BlogListingView }: {
    legacySection?: SectionIndex;
    blogArchiveView?: BlogArchiveView;
  } = {},
) {
  const match = await admitSectionIndex(locale, requested, query, legacySection);
  const links = <LanguageLinks locale={locale} routes={match.routes} />;
  return match.section === "blog"
    ? renderBlogIndex(locale, match.canonical, query, blogArchiveView, links)
    : renderForumIndex(locale, query, links);
}

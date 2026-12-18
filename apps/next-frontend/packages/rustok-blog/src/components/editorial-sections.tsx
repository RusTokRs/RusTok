import { getTranslations } from "@rustok/next-fluent/server";
import Image from "next/image";
import Link from "@/shared/locale/shopper-navigation";
import type { BlogCategoryDirectoryEntry, BlogEditorialFeed, BlogPostSummary } from "../api/posts";
import { blogLayoutHref } from "../utils/layout";

interface EditorialProps {
  locale: string;
  indexHref: string;
  feed: BlogEditorialFeed | null;
  directory: BlogCategoryDirectoryEntry[] | null;
  latestLimit: number | null;
  featuredPinnedOnly: boolean;
  featuredSlug: string | null;
  showLatest: boolean;
  showCategories: boolean;
}

async function EditorialSearch({ locale, indexHref }: Pick<EditorialProps, "locale" | "indexHref">) {
  const t = await getTranslations("Blog");
  return (
    <div className="my-4 flex flex-wrap items-center justify-between gap-3">
      <form method="GET" action={indexHref} className="flex items-center gap-2">
        <input type="hidden" name="view" value="archive" />
        <input type="search" name="q" aria-label={t("listing.search")} placeholder={t("listing.search")}
          className="rounded-xl border border-border bg-card px-3 py-2 text-sm" />
        <button type="submit" aria-label={t("listing.search")} className="rounded-xl border border-border px-3 py-2 text-sm">→</button>
      </form>
      <Link href={blogLayoutHref(indexHref, { view: "archive" })} lang={locale} className="text-sm font-medium text-primary hover:underline">
        {t("article.back")}
      </Link>
    </div>
  );
}

function EditorialCard({ post, locale, featured = false }: { post: BlogPostSummary; locale: string; featured?: boolean }) {
  const href = post.slug ? `/${locale}/blog/${encodeURIComponent(post.slug)}` : null;
  return (
    <article className={featured && post.featuredImageUrl
      ? "overflow-hidden rounded-3xl border border-border bg-card md:grid md:grid-cols-2"
      : "overflow-hidden rounded-2xl border border-border bg-card"}>
      {post.featuredImageUrl && (
        <Image src={post.featuredImageUrl} alt="" width={800} height={450} unoptimized
          className="aspect-video h-full w-full object-cover" />
      )}
      <div lang={post.effectiveLocale} className={featured ? "space-y-3 p-6 md:p-10" : "space-y-2 p-4"}>
        {post.categoryName && <p className="text-xs font-semibold uppercase tracking-wide text-primary">{post.categoryName}</p>}
        <h3 className={featured ? "text-3xl font-bold tracking-tight" : "text-lg font-semibold"}>
          {href ? <Link href={href} className="hover:underline">{post.title}</Link> : post.title}
        </h3>
        {post.excerpt && <p className="line-clamp-3 text-sm leading-relaxed text-muted-foreground">{post.excerpt}</p>}
      </div>
    </article>
  );
}

export async function BlogEditorialSection({
  locale, indexHref, feed, directory, latestLimit, featuredPinnedOnly, featuredSlug, showCategories, showLatest, section,
}: EditorialProps & { section: "featured" | "categories" | "latest" }) {
  const t = await getTranslations("Blog");
  const empty = <p className="text-sm text-muted-foreground">{t(feed === null ? "editorial.unavailable" : "listing.emptyTitle")}</p>;
  const search = <EditorialSearch indexHref={indexHref} locale={locale} />;
  if (section === "featured") {
    const featured = feed?.featured;
    const featuredEmpty = feed !== null && (featuredSlug || featuredPinnedOnly)
      ? <p className="text-sm text-muted-foreground">{featuredSlug
        ? t("editorial.manualUnavailable") : t("editorial.noPinned")}</p>
      : empty;
    return <>{featured ? <EditorialCard post={featured} locale={locale} featured /> : featuredEmpty}{!showLatest && !showCategories && search}</>;
  }
  if (section === "categories") {
    return <>
      {directory === null ? (
        <p className="text-sm text-muted-foreground">{t("editorial.categoriesUnavailable")}</p>
      ) : directory.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("editorial.categoriesEmpty")}</p>
      ) : (
        <ul className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
          {directory.map(({ id, name, effectiveLocale }) => (
            <li key={id} lang={effectiveLocale}>
              <Link href={blogLayoutHref(indexHref, { view: "archive", category: id })}
                className="block rounded-xl border border-border bg-card px-4 py-3 font-medium hover:bg-muted">{name}</Link>
            </li>
          ))}
        </ul>
      )}
      {!showLatest && search}
    </>;
  }
  const latest = feed?.latest ?? [];
  const recent = latestLimit === null ? latest : latest.slice(0, latestLimit);
  return <>
    {search}
    {recent.length > 0 ? <div className="grid gap-5 sm:grid-cols-2 lg:grid-cols-3">
      {recent.map((post) => <EditorialCard key={post.id} post={post} locale={locale} />)}
    </div> : empty}
  </>;
}

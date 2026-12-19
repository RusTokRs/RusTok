import { getTranslations } from "@rustok/next-fluent/server";
import Image from "next/image";
import Link from "@/shared/locale/shopper-navigation";
import type { BlogCategoryDirectoryEntry, BlogEditorialFeed, BlogEditorialPost, BlogTagDirectoryEntry } from "../api/posts";
import { blogFeedHref } from "../utils/feed";
import { formatBlogPublicationDate } from "../utils/publication-date";
import { blogCategoryArchiveHref, blogEditorialLatestArchive, blogLayoutHref, blogSearchCategoryScope, type BlogEditorialFilteredArchive } from "../utils/layout";

interface EditorialProps {
  locale: string;
  indexHref: string;
  feed: BlogEditorialFeed | null;
  directory: BlogCategoryDirectoryEntry[] | null;
  categoryLimit?: 3 | 6 | 9 | undefined;
  latestLimit: number | null;
  latestList?: boolean;
  latestCategoryId: string | null;
  latestTag?: string | undefined;
  featuredPinnedOnly: boolean;
  featuredWide?: boolean;
  featuredSlug: string | null;
  showEmbeddedSearch: boolean;
  hideUnfilteredArchive?: boolean;
  showAuthor?: boolean;
  showPublicationDate?: boolean;
  showExcerpt?: boolean;
}

async function BlogEditorialArchiveLink({ locale, href, kind }: {
  locale: string; href: string; kind: BlogEditorialFilteredArchive["kind"] | "all";
}) {
  const t = await getTranslations("Blog");
  return (
    <Link href={href} lang={locale} className="text-sm font-medium text-primary hover:underline">
      {kind === "collection" ? t("editorial.collectionArchive")
        : kind === "category" ? t("editorial.categoryArchive") : t("article.back")}
    </Link>
  );
}

export async function BlogEditorialSearch({
  locale, indexHref, filteredArchive, searchCategoryId, hideUnfilteredArchive = false,
}: Pick<EditorialProps, "locale" | "indexHref"> & {
  filteredArchive?: BlogEditorialFilteredArchive | null;
  searchCategoryId?: string | undefined;
  hideUnfilteredArchive?: boolean;
}) {
  // A present but malformed setting must not fall back to the whole Blog.
  const category = blogSearchCategoryScope(searchCategoryId);
  if (category === null) return null;
  const archive = category ? { href: blogCategoryArchiveHref(indexHref, category), kind: "category" as const } : filteredArchive;
  const t = await getTranslations("Blog");
  return (
    <div className="my-4 flex flex-wrap items-center justify-between gap-3">
      <form method="GET" action={indexHref} className="flex items-center gap-2">
        <input type="hidden" name="view" value="archive" />
        {category && <input type="hidden" name="category" value={category} />}
        <input type="search" name="q" aria-label={t("listing.search")} placeholder={t("listing.search")}
          className="rounded-xl border border-border bg-card px-3 py-2 text-sm" />
        <button type="submit" aria-label={t("listing.search")} className="rounded-xl border border-border px-3 py-2 text-sm">→</button>
      </form>
      {(!hideUnfilteredArchive || archive) && (
        <BlogEditorialArchiveLink locale={locale}
          href={archive?.href ?? blogLayoutHref(indexHref, { view: "archive" })}
          kind={archive?.kind ?? "all"} />
      )}
    </div>
  );
}

export async function BlogEditorialArchive({ locale, indexHref, label }: Pick<EditorialProps, "locale" | "indexHref"> & {
  label?: string | undefined;
}) {
  const t = await getTranslations("Blog");
  return (
    <Link href={blogLayoutHref(indexHref, { view: "archive" })} lang={label === undefined ? locale : undefined}
      className="inline-flex rounded-xl border border-border px-4 py-2 text-sm font-medium hover:bg-muted focus-visible:underline">
      {label ?? t("editorial.openArchive")}
    </Link>
  );
}

export async function BlogEditorialTags({ indexHref, tags, limit = 12 }: {
  indexHref: string; tags: BlogTagDirectoryEntry[] | null; limit?: 4 | 8 | 12;
}) {
  const t = await getTranslations("Blog");
  if (!tags?.length) {
    return <p className="text-sm text-muted-foreground">
      {tags === null ? t("editorial.tagsUnavailable") : t("editorial.tagsEmpty")}
    </p>;
  }
  return (
    <ul className="flex flex-wrap gap-2">
      {tags.slice(0, limit).map(({ id, name, slug, effectiveLocale }) => (
        <li key={id} lang={effectiveLocale}>
          <Link href={blogLayoutHref(indexHref, { view: "archive", tag: slug })}
            className="inline-flex rounded-full border border-border bg-card px-3 py-1.5 text-sm hover:bg-muted">
            {name}
          </Link>
        </li>
      ))}
    </ul>
  );
}

export async function BlogEditorialRss({ locale }: { locale: string }) {
  const t = await getTranslations("Blog");
  return (
    <div className="flex flex-wrap items-center gap-3 rounded-2xl border border-border bg-card px-4 py-3">
      <p className="text-sm text-muted-foreground">{t("editorial.rssHelp")}</p>
      <a href={blogFeedHref(locale)} rel="alternate" type="application/rss+xml"
        className="rounded-xl border border-border px-3 py-2 text-sm font-medium hover:bg-muted">
        {t("editorial.rssOpen")}
      </a>
    </div>
  );
}

function EditorialCard({ post, locale, indexHref, featured = false, wide = false, list = false, showAuthor, showPublicationDate, showExcerpt }: {
  post: BlogEditorialPost; locale: string; indexHref: string; featured?: boolean; wide?: boolean; list?: boolean;
  showAuthor: boolean; showPublicationDate: boolean; showExcerpt: boolean;
}) {
  const href = post.slug?.trim() ? `/${locale}/blog/${encodeURIComponent(post.slug)}` : null;
  const author = showAuthor ? post.authorProfile?.displayName.trim() : null;
  const publishedDate = showPublicationDate ? formatBlogPublicationDate(post.publishedAt, locale) : null;
  const cover = post.featuredImageUrl ? (
    <Image src={post.featuredImageUrl} alt="" width={800} height={450} unoptimized
      className={list
        ? "aspect-video h-full w-full object-cover sm:aspect-auto"
        : wide
          ? "aspect-video w-full object-cover md:aspect-[21/9]"
          : "aspect-video h-full w-full object-cover"} />
  ) : null;
  return (
    <article className={featured && post.featuredImageUrl
      ? wide
        ? "overflow-hidden rounded-3xl border border-border bg-card"
        : "overflow-hidden rounded-3xl border border-border bg-card md:grid md:grid-cols-2"
      : list && post.featuredImageUrl
        ? "overflow-hidden rounded-2xl border border-border bg-card sm:grid sm:grid-cols-[12rem_minmax(0,1fr)]"
        : "overflow-hidden rounded-2xl border border-border bg-card"}>
      {cover && href ? (
        <Link href={href} prefetch={false} aria-label={post.title} lang={post.effectiveLocale}
          className="grid min-w-0 focus-visible:outline focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-primary">
          {cover}
        </Link>
      ) : cover}
      <div lang={post.effectiveLocale} className={featured ? "space-y-3 p-6 md:p-10" : "space-y-2 p-4"}>
        {post.categoryName && (
          <p className="text-xs font-semibold uppercase tracking-wide text-primary">
            {post.categoryId ? (
              <Link href={blogCategoryArchiveHref(indexHref, post.categoryId)}
                className="underline-offset-4 hover:underline focus-visible:underline">
                {post.categoryName}
              </Link>
            ) : post.categoryName}
          </p>
        )}
        <h3 className={featured ? "text-3xl font-bold tracking-tight" : "text-lg font-semibold"}>
          {href ? <Link href={href} className="hover:underline focus-visible:underline">{post.title}</Link> : post.title}
        </h3>
        {(author || publishedDate) && (
          <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1 text-xs text-muted-foreground">
            {author && <span className="font-medium text-foreground">{author}</span>}
            {publishedDate && <time dateTime={publishedDate.dateTime} lang={locale}>{publishedDate.label}</time>}
          </div>
        )}
        {showExcerpt && post.excerpt && <p className="line-clamp-3 text-sm leading-relaxed text-muted-foreground">{post.excerpt}</p>}
      </div>
    </article>
  );
}

export async function BlogEditorialSection({
  locale, indexHref, feed, directory, categoryLimit, latestLimit, latestCategoryId, latestTag, featuredPinnedOnly, featuredSlug, showEmbeddedSearch, section,
  showAuthor = true, showPublicationDate = true, showExcerpt = true, latestList = false, featuredWide = false,
  hideUnfilteredArchive = false,
}: EditorialProps & { section: "featured" | "categories" | "latest" }) {
  const t = await getTranslations("Blog");
  const empty = <p className="text-sm text-muted-foreground">{t(feed === null ? "editorial.unavailable" : "listing.emptyTitle")}</p>;
  const filteredArchive = section === "latest"
    ? blogEditorialLatestArchive(indexHref, latestCategoryId, latestTag, feed)
    : null;
  const search = showEmbeddedSearch
    ? <BlogEditorialSearch indexHref={indexHref} locale={locale} filteredArchive={filteredArchive} hideUnfilteredArchive={hideUnfilteredArchive} />
    : null;
  if (section === "featured") {
    const featured = feed?.featured;
    const featuredEmpty = feed !== null && (featuredSlug || featuredPinnedOnly)
      ? <p className="text-sm text-muted-foreground">{featuredSlug
        ? t("editorial.manualUnavailable") : t("editorial.noPinned")}</p>
      : empty;
    return <>{featured ? <EditorialCard post={featured} locale={locale} indexHref={indexHref} wide={featuredWide}
      showAuthor={showAuthor} showPublicationDate={showPublicationDate} showExcerpt={showExcerpt} featured /> : featuredEmpty}{search}</>;
  }
  if (section === "categories") {
    const categories = categoryLimit === undefined ? directory : directory?.slice(0, categoryLimit);
    return <>
      {directory === null ? (
        <p className="text-sm text-muted-foreground">{t("editorial.categoriesUnavailable")}</p>
      ) : directory.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("editorial.categoriesEmpty")}</p>
      ) : (
        <ul className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
          {categories?.map(({ id, name, effectiveLocale }) => (
            <li key={id} lang={effectiveLocale}>
              <Link href={blogCategoryArchiveHref(indexHref, id)}
                className="block rounded-xl border border-border bg-card px-4 py-3 font-medium hover:bg-muted">{name}</Link>
            </li>
          ))}
        </ul>
      )}
      {search}
    </>;
  }
  const latest = feed?.latest ?? [];
  const recent = latestLimit === null ? latest : latest.slice(0, latestLimit);
  return <>
    {search ?? (filteredArchive && <div className="my-4">
      <BlogEditorialArchiveLink locale={locale} {...filteredArchive} />
    </div>)}
    {recent.length > 0 ? <div className={latestList ? "grid gap-4" : "grid gap-5 sm:grid-cols-2 lg:grid-cols-3"}>
      {recent.map((post) => <EditorialCard key={post.id} post={post} locale={locale} indexHref={indexHref} list={latestList}
        showAuthor={showAuthor} showPublicationDate={showPublicationDate} showExcerpt={showExcerpt} />)}
    </div> : empty}
  </>;
}

import { forLocale } from "@rustok/next-fluent/server";
import { DEFAULT_SHOP_SEGMENT, resolveShopRoute } from "@/features/shop/routes";
import Link from "@/shared/locale/shopper-navigation";
import { Button } from "@/shared/ui/base/button";
import { resolveNativeSectionIndex, sectionIndexHref } from "./routes";

/** Entrances to the owner indexes, not a replacement for a Page Builder menu. */
export async function StorefrontSectionNavigation({ locale, tenantSlug, enabledModules }: {
  locale: string;
  tenantSlug: string | null;
  enabledModules: readonly string[];
}) {
  const [shop, blog, forum] = await Promise.all([
    enabledModules.includes("commerce") && enabledModules.includes("product")
      ? resolveShopRoute(tenantSlug, locale, DEFAULT_SHOP_SEGMENT)
      : null,
    enabledModules.includes("blog") ? resolveNativeSectionIndex("blog", locale) : null,
    enabledModules.includes("forum") ? resolveNativeSectionIndex("forum", locale) : null,
  ]);
  if (!shop && !blog && !forum) return null;
  const [shell, catalog, blogMessages, forumMessages] = await Promise.all([
    forLocale(locale, "Storefront"),
    shop ? forLocale(locale, "Catalog") : null,
    blog ? forLocale(locale, "Blog") : null,
    forum ? forLocale(locale, "Forum") : null,
  ]);

  return (
    <nav aria-label={shell("sectionNavigation")} className="mt-4">
      <ul className="flex flex-wrap gap-2">
        {shop && catalog && (
          <li><Button size="sm" variant="outline" asChild><Link href={shop.href}>{catalog("shopTitle")}</Link></Button></li>
        )}
        {blog && blogMessages && (
          <li><Button size="sm" variant="outline" asChild><Link href={sectionIndexHref(locale, blog.canonical)}>{blogMessages("listing.badge")}</Link></Button></li>
        )}
        {forum && forumMessages && (
          <li><Button size="sm" variant="outline" asChild><Link href={sectionIndexHref(locale, forum.canonical)}>{forumMessages("forumIndex")}</Link></Button></li>
        )}
      </ul>
    </nav>
  );
}

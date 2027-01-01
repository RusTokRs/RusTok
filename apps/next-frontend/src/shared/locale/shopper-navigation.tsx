"use client";

import { createContext, useContext, useMemo, type ComponentProps, type ReactNode } from "react";
import Link from "next/link";
import { usePathname, useRouter } from "next/navigation";
import { cleanStorefrontHref } from "./public-path";

const ShopperLocale = createContext("");

export function ShopperNavigationProvider({ locale, clean, children }: {
  locale: string;
  clean: boolean;
  children: ReactNode;
}) {
  return <ShopperLocale.Provider value={clean ? locale : ""}>{children}</ShopperLocale.Provider>;
}

export default function StorefrontLink({ href, ...props }: ComponentProps<typeof Link>) {
  const locale = useContext(ShopperLocale);
  return <Link {...props} href={typeof href === "string" ? cleanStorefrontHref(href, locale) : href} />;
}

export function useStorefrontRouter() {
  const router = useRouter();
  const locale = useContext(ShopperLocale);
  return useMemo(() => ({
    ...router,
    push: (...[href, options]: Parameters<typeof router.push>) =>
      router.push(cleanStorefrontHref(href, locale), options),
    replace: (...[href, options]: Parameters<typeof router.replace>) =>
      router.replace(cleanStorefrontHref(href, locale), options),
  }), [router, locale]);
}

/** The public document path, including clean shopper navigation, is also the
 * base of any document-relative stylesheet resources. */
export function useStorefrontPathname(): string {
  const pathname = usePathname();
  const locale = useContext(ShopperLocale);
  if (!pathname) throw new Error("Storefront pathname is not available");
  return cleanStorefrontHref(pathname, locale);
}

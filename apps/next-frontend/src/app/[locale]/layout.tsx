import type { ReactNode } from "react";
import { setRequestLocale } from "@rustok/next-fluent/server";
import { StorefrontHeader } from "@/widgets/header/storefront-header";
import { StorefrontProviders } from "@/widgets/providers/storefront-providers";
import { ShopperNavigationProvider } from "@/shared/locale/shopper-navigation";
import { readStorefrontLocaleMode } from "@/shared/locale/read-storefront-mode";
import { getStorefrontTenantSlug } from "@/shared/api/modules";

export default async function LocaleLayout({
  children,
  params,
}: {
  children: ReactNode;
  params: Promise<{ locale: string }>;
}) {
  const { locale } = await params;

  setRequestLocale(locale);
  const tenantSlug = getStorefrontTenantSlug();
  const localeMode = await readStorefrontLocaleMode();

  return (
    <ShopperNavigationProvider locale={locale} clean={localeMode === "shopper"}>
      <StorefrontProviders locale={locale} tenantSlug={tenantSlug}>
        <StorefrontHeader locale={locale} clean={localeMode === "shopper"} />
        {children}
      </StorefrontProviders>
    </ShopperNavigationProvider>
  );
}

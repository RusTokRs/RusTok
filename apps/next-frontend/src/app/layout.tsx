import "@/styles/globals.css";
import type { Metadata } from "next";
import type { ReactNode } from "react";
import { FluentProvider } from "@rustok/next-fluent/client";
import { getLocale, getMessages } from "@rustok/next-fluent/server";
import "../i18n";

import { buildRequestSeoMetadata } from "@/shared/seo/request-site.server";

import { EnabledModulesProvider } from "./providers/enabled-modules-provider";

export async function generateMetadata(): Promise<Metadata> {
  return buildRequestSeoMetadata();
}

export default async function RootLayout({
  children,
}: {
  children: ReactNode;
}) {
  const locale = await getLocale();
  const messages = await getMessages();

  return (
    <html lang={locale}>
      <body className="min-h-screen bg-background text-foreground">
        <FluentProvider locale={locale} messages={messages}>
          <EnabledModulesProvider>{children}</EnabledModulesProvider>
        </FluentProvider>
      </body>
    </html>
  );
}

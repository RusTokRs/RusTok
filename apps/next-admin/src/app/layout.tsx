import { Providers } from '@/widgets/app-shell';
import { auth } from '@/auth';
import { Toaster } from '@/shared/ui/toast/toaster';
import { fontVariables } from '@/shared/lib/themes/font.config';
import { DEFAULT_THEME, META_THEME_COLORS } from '@/shared/lib/themes/theme.config';
import ThemeProvider from '@/shared/lib/themes/theme-provider';
import { cn } from '@/shared/lib/utils';
import type { Metadata, Viewport } from 'next';
import { cookies, headers } from 'next/headers';
import { CSP_NONCE_HEADER, isValidCspNonce } from '@rustok/next-security';
import { FluentProvider } from '@rustok/next-fluent/client';
import { getLocale, getMessages } from '@rustok/next-fluent/server';
import '@/i18n/request';
import { NuqsAdapter } from 'nuqs/adapters/next/app';
import '../styles/globals.css';

export const metadata: Metadata = {
  title: 'RusToK Admin',
  description: 'RusToK Administration Dashboard'
};

export const viewport: Viewport = {
  themeColor: META_THEME_COLORS.light
};

export default async function RootLayout({
  children
}: {
  children: React.ReactNode;
}) {
  const headerNonce = (await headers()).get(CSP_NONCE_HEADER);
  const nonce = isValidCspNonce(headerNonce) ? headerNonce : undefined;
  const cookieStore = await cookies();
  const activeThemeValue = cookieStore.get('active_theme')?.value;
  const themeToApply = activeThemeValue || DEFAULT_THEME;
  const session = await auth();
  const locale = await getLocale();
  const messages = await getMessages();

  return (
    <html lang={locale} suppressHydrationWarning data-theme={themeToApply}>
      <body
        className={cn(
          'bg-background overflow-hidden overscroll-none font-sans antialiased',
          fontVariables
        )}
      >
        <FluentProvider messages={messages} locale={locale}>
          <NuqsAdapter>
            <ThemeProvider
              nonce={nonce}
              attribute='class'
              defaultTheme='system'
              enableSystem
            >
              <Providers activeThemeValue={themeToApply} session={session}>
                <Toaster />
                {children}
              </Providers>
            </ThemeProvider>
          </NuqsAdapter>
        </FluentProvider>
      </body>
    </html>
  );
}

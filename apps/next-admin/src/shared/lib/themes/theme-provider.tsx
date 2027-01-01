'use client';

import { useEffect } from 'react';
import {
  ThemeProvider as NextThemesProvider,
  type ThemeProviderProps
} from 'next-themes';
import { bindDocumentTheme } from './document-theme';

export default function ThemeProvider({
  children,
  ...props
}: Omit<ThemeProviderProps, 'enableColorScheme' | 'disableTransitionOnChange'>) {
  // next-themes otherwise writes an inline color-scheme and injects a
  // temporary style element on changes. The host stylesheet owns both.
  useEffect(() => bindDocumentTheme(document), []);

  return (
    <NextThemesProvider
      {...props}
      enableColorScheme={false}
      disableTransitionOnChange={false}
    >
      {children}
    </NextThemesProvider>
  );
}

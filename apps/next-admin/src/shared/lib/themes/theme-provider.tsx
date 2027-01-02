'use client';

import { useEffect, useState } from 'react';
import {
  ThemeProvider as NextThemesProvider,
  type ThemeProviderProps
} from 'next-themes';
import { bindDocumentTheme } from './document-theme';

export default function ThemeProvider({
  children,
  nonce,
  ...props
}: Omit<ThemeProviderProps, 'enableColorScheme' | 'disableTransitionOnChange'>) {
  // next-themes otherwise writes an inline color-scheme and injects a
  // temporary style element on changes. The host stylesheet owns both.
  useEffect(() => bindDocumentTheme(document), []);
  // RSC requests have new nonces, but the current HTML document owns the
  // browser policy until a real document navigation establishes another.
  const [documentNonce] = useState(nonce);

  return (
    <NextThemesProvider
      {...props}
      nonce={documentNonce}
      enableColorScheme={false}
      disableTransitionOnChange={false}
    >
      {children}
    </NextThemesProvider>
  );
}
